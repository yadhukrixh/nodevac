#include <CoreFoundation/CoreFoundation.h>
#include <CoreServices/CoreServices.h>
#include <errno.h>
#include <libproc.h>
#include <limits.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/attr.h>
#include <sys/mount.h>
#include <sys/proc_info.h>
#include <sys/sysctl.h>
#include <unistd.h>

typedef struct {
    int32_t pid;
    int32_t ppid;
    char comm[64];
    char exe_path[PATH_MAX];
    char cwd[PATH_MAX];
    char args[2048];
    int32_t args_len;
} nh_proc_record_t;

typedef struct {
    char volume_id[64];
    char mount_point[PATH_MAX];
    char fs_type[32];
    int32_t is_local;
} nh_volume_info_t;

typedef void (*nh_fsevent_cb_t)(const char *path, uint32_t flags, void *ctx);

typedef struct {
    pthread_t thread;
    pthread_mutex_t mu;
    pthread_cond_t cond;
    int ready;
    int stopped;
    CFRunLoopRef run_loop;
    FSEventStreamRef stream;
    nh_fsevent_cb_t cb;
    void *ctx;
    CFMutableArrayRef paths_cf;
    double latency;
} nh_fsevent_handle_t;

static void extract_proc_args(int32_t pid, char *out_buf, size_t out_cap, int32_t *out_len) {
    *out_len = 0;
    out_buf[0] = '\0';

    int mib[3] = {CTL_KERN, KERN_PROCARGS2, pid};
    size_t size = 0;
    if (sysctl(mib, 3, NULL, &size, NULL, 0) != 0 || size < sizeof(int)) {
        return;
    }
    if (size > 65536) {
        size = 65536;
    }
    char *buf = (char *)malloc(size);
    if (!buf) {
        return;
    }
    if (sysctl(mib, 3, buf, &size, NULL, 0) != 0 || size < sizeof(int)) {
        free(buf);
        return;
    }

    int argc = 0;
    memcpy(&argc, buf, sizeof(int));
    if (argc <= 0 || argc > 512) {
        free(buf);
        return;
    }

    size_t pos = sizeof(int);
    // Skip executable path
    while (pos < size && buf[pos] != '\0') {
        pos++;
    }
    // Skip null padding bytes
    while (pos < size && buf[pos] == '\0') {
        pos++;
    }

    size_t write_pos = 0;
    int parsed = 0;
    while (pos < size && parsed < argc) {
        size_t arg_start = pos;
        while (pos < size && buf[pos] != '\0') {
            pos++;
        }
        size_t arg_len = pos - arg_start;
        if (parsed > 0 && write_pos + 1 < out_cap) {
            out_buf[write_pos++] = '\x1f';
        }
        if (arg_len > 0 && write_pos < out_cap - 1) {
            size_t copy_len = arg_len;
            if (write_pos + copy_len >= out_cap) {
                copy_len = out_cap - 1 - write_pos;
            }
            memcpy(out_buf + write_pos, buf + arg_start, copy_len);
            write_pos += copy_len;
        }
        parsed++;
        pos++;
    }
    out_buf[write_pos] = '\0';
    *out_len = (int32_t)write_pos;
    free(buf);
}

int32_t nh_list_user_processes(nh_proc_record_t **out_records, int32_t *out_count) {
    if (!out_records || !out_count) {
        return -1;
    }
    *out_records = NULL;
    *out_count = 0;

    int est = proc_listallpids(NULL, 0);
    if (est <= 0) {
        return 0;
    }
    int cap_pids = est + 64;
    pid_t *pids = (pid_t *)malloc(sizeof(pid_t) * (size_t)cap_pids);
    if (!pids) {
        return -1;
    }
    int num_pids = proc_listallpids(pids, (int)(sizeof(pid_t) * (size_t)cap_pids));
    if (num_pids <= 0) {
        free(pids);
        return 0;
    }

    uid_t my_uid = getuid();
    nh_proc_record_t *records = (nh_proc_record_t *)calloc((size_t)num_pids, sizeof(nh_proc_record_t));
    if (!records) {
        free(pids);
        return -1;
    }

    int32_t count = 0;
    for (int i = 0; i < num_pids; i++) {
        pid_t pid = pids[i];
        if (pid <= 1) {
            continue;
        }

        struct proc_taskallinfo tai;
        memset(&tai, 0, sizeof(tai));
        int ret = proc_pidinfo(pid, PROC_PIDTASKALLINFO, 0, &tai, sizeof(tai));
        if (ret != (int)sizeof(tai)) {
            continue;
        }
        if (tai.pbsd.pbi_uid != my_uid) {
            continue;
        }

        nh_proc_record_t *rec = &records[count];
        rec->pid = pid;
        rec->ppid = (int32_t)tai.pbsd.pbi_ppid;
        strncpy(rec->comm, tai.pbsd.pbi_comm, sizeof(rec->comm) - 1);
        rec->comm[sizeof(rec->comm) - 1] = '\0';

        int path_ret = proc_pidpath(pid, rec->exe_path, sizeof(rec->exe_path));
        if (path_ret <= 0) {
            rec->exe_path[0] = '\0';
        } else {
            rec->exe_path[sizeof(rec->exe_path) - 1] = '\0';
        }

        struct proc_vnodepathinfo vpi;
        memset(&vpi, 0, sizeof(vpi));
        int vpi_ret = proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, &vpi, sizeof(vpi));
        if (vpi_ret == (int)sizeof(vpi)) {
            strncpy(rec->cwd, vpi.pvi_cdir.vip_path, sizeof(rec->cwd) - 1);
            rec->cwd[sizeof(rec->cwd) - 1] = '\0';
        } else {
            rec->cwd[0] = '\0';
        }

        extract_proc_args(pid, rec->args, sizeof(rec->args), &rec->args_len);
        count++;
    }

    free(pids);
    *out_records = records;
    *out_count = count;
    return 0;
}

void nh_free_processes(nh_proc_record_t *records) {
    free(records);
}

static int path_has_prefix(const char *path, const char *prefix, size_t prefix_len) {
    if (strncmp(path, prefix, prefix_len) != 0) {
        return 0;
    }
    char next = path[prefix_len];
    return next == '\0' || next == '/';
}

int32_t nh_proc_has_open_path(int32_t pid, const char *prefix) {
    if (pid <= 1 || !prefix || prefix[0] == '\0') {
        return 0;
    }
    size_t prefix_len = strlen(prefix);
    while (prefix_len > 1 && prefix[prefix_len - 1] == '/') {
        prefix_len--;
    }

    int buf_size = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (buf_size <= 0) {
        return 0;
    }
    // Add headroom in case fds are opened concurrently
    buf_size += (int)(sizeof(struct proc_fdinfo) * 16);
    struct proc_fdinfo *fds = (struct proc_fdinfo *)malloc((size_t)buf_size);
    if (!fds) {
        return 0;
    }
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, buf_size);
    if (bytes <= 0) {
        free(fds);
        return 0;
    }

    int num_fds = bytes / (int)sizeof(struct proc_fdinfo);
    int found = 0;
    for (int i = 0; i < num_fds; i++) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_VNODE) {
            continue;
        }
        struct vnode_fdinfowithpath vfi;
        memset(&vfi, 0, sizeof(vfi));
        int ret = proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDVNODEPATHINFO, &vfi, sizeof(vfi));
        if (ret == (int)sizeof(vfi)) {
            if (path_has_prefix(vfi.pvip.vip_path, prefix, prefix_len)) {
                found = 1;
                break;
            }
        }
    }
    free(fds);
    return found;
}

typedef struct {
    uint32_t length;
    uuid_t vol_uuid;
} __attribute__((aligned(4), packed)) nh_vol_uuid_attr_t;

int32_t nh_stat_volume(const char *path, nh_volume_info_t *out) {
    if (!path || !out) {
        return -1;
    }
    memset(out, 0, sizeof(*out));
    struct statfs sfs;
    if (statfs(path, &sfs) != 0) {
        return -1;
    }

    strncpy(out->mount_point, sfs.f_mntonname, sizeof(out->mount_point) - 1);
    strncpy(out->fs_type, sfs.f_fstypename, sizeof(out->fs_type) - 1);
    out->is_local = (sfs.f_flags & MNT_LOCAL) ? 1 : 0;

    struct attrlist alist;
    memset(&alist, 0, sizeof(alist));
    alist.bitmapcount = ATTR_BIT_MAP_COUNT;
    alist.volattr = ATTR_VOL_INFO | ATTR_VOL_UUID;

    nh_vol_uuid_attr_t attrbuf;
    memset(&attrbuf, 0, sizeof(attrbuf));
    if (getattrlist(sfs.f_mntonname, &alist, &attrbuf, sizeof(attrbuf), 0) == 0 &&
        attrbuf.length >= sizeof(attrbuf)) {
        uuid_string_t uuid_str;
        uuid_unparse_upper(attrbuf.vol_uuid, uuid_str);
        // Check if UUID is all zeros
        int non_zero = 0;
        for (size_t i = 0; i < sizeof(uuid_t); i++) {
            if (attrbuf.vol_uuid[i] != 0) {
                non_zero = 1;
                break;
            }
        }
        if (non_zero) {
            strncpy(out->volume_id, uuid_str, sizeof(out->volume_id) - 1);
            return 0;
        }
    }

    snprintf(out->volume_id, sizeof(out->volume_id), "fsid:%08x-%08x",
             (uint32_t)sfs.f_fsid.val[0], (uint32_t)sfs.f_fsid.val[1]);
    return 0;
}

static void fsevents_callback(
    ConstFSEventStreamRef streamRef,
    void *clientCallBackInfo,
    size_t numEvents,
    void *eventPaths,
    const FSEventStreamEventFlags eventFlags[],
    const FSEventStreamEventId eventIds[]
) {
    nh_fsevent_handle_t *h = (nh_fsevent_handle_t *)clientCallBackInfo;
    if (!h || !h->cb) {
        return;
    }
    char **paths = (char **)eventPaths;
    for (size_t i = 0; i < numEvents; i++) {
        if (paths[i]) {
            h->cb(paths[i], (uint32_t)eventFlags[i], h->ctx);
        }
    }
}

static void *fsevents_thread_main(void *arg) {
    nh_fsevent_handle_t *h = (nh_fsevent_handle_t *)arg;

    FSEventStreamContext ctx = {0, h, NULL, NULL, NULL};
    FSEventStreamRef stream = FSEventStreamCreate(
        kCFAllocatorDefault,
        &fsevents_callback,
        &ctx,
        h->paths_cf,
        kFSEventStreamEventIdSinceNow,
        h->latency,
        kFSEventStreamCreateFlagFileEvents
    );

    CFRunLoopRef rl = CFRunLoopGetCurrent();

    pthread_mutex_lock(&h->mu);
    h->run_loop = rl;
    h->stream = stream;
    h->ready = 1;
    int already_stopped = h->stopped;
    pthread_cond_broadcast(&h->cond);
    pthread_mutex_unlock(&h->mu);

    if (!already_stopped && stream != NULL) {
        FSEventStreamScheduleWithRunLoop(stream, rl, kCFRunLoopDefaultMode);
        FSEventStreamStart(stream);
        CFRunLoopRun();
        FSEventStreamStop(stream);
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
    } else if (stream != NULL) {
        FSEventStreamRelease(stream);
    }

    pthread_mutex_lock(&h->mu);
    h->stream = NULL;
    h->run_loop = NULL;
    pthread_mutex_unlock(&h->mu);
    return NULL;
}

nh_fsevent_handle_t *nh_fsevents_start(
    const char **paths,
    int32_t path_count,
    double latency_secs,
    nh_fsevent_cb_t cb,
    void *ctx
) {
    if (!paths || path_count <= 0 || !cb) {
        return NULL;
    }

    nh_fsevent_handle_t *h = (nh_fsevent_handle_t *)calloc(1, sizeof(nh_fsevent_handle_t));
    if (!h) {
        return NULL;
    }
    pthread_mutex_init(&h->mu, NULL);
    pthread_cond_init(&h->cond, NULL);
    h->cb = cb;
    h->ctx = ctx;
    h->latency = latency_secs > 0.05 ? latency_secs : 0.5;
    h->paths_cf = CFArrayCreateMutable(kCFAllocatorDefault, path_count, &kCFTypeArrayCallBacks);
    if (!h->paths_cf) {
        free(h);
        return NULL;
    }

    for (int32_t i = 0; i < path_count; i++) {
        if (!paths[i]) {
            continue;
        }
        CFStringRef cf_str = CFStringCreateWithCString(
            kCFAllocatorDefault, paths[i], kCFStringEncodingUTF8);
        if (cf_str) {
            CFArrayAppendValue(h->paths_cf, cf_str);
            CFRelease(cf_str);
        }
    }

    if (CFArrayGetCount(h->paths_cf) == 0) {
        CFRelease(h->paths_cf);
        pthread_cond_destroy(&h->cond);
        pthread_mutex_destroy(&h->mu);
        free(h);
        return NULL;
    }

    if (pthread_create(&h->thread, NULL, &fsevents_thread_main, h) != 0) {
        CFRelease(h->paths_cf);
        pthread_cond_destroy(&h->cond);
        pthread_mutex_destroy(&h->mu);
        free(h);
        return NULL;
    }

    pthread_mutex_lock(&h->mu);
    while (!h->ready) {
        pthread_cond_wait(&h->cond, &h->mu);
    }
    pthread_mutex_unlock(&h->mu);
    return h;
}

void nh_fsevents_stop(nh_fsevent_handle_t *h) {
    if (!h) {
        return;
    }
    pthread_mutex_lock(&h->mu);
    h->stopped = 1;
    if (h->run_loop) {
        CFRunLoopStop(h->run_loop);
    }
    pthread_mutex_unlock(&h->mu);

    pthread_join(h->thread, NULL);
    if (h->paths_cf) {
        CFRelease(h->paths_cf);
    }
    pthread_cond_destroy(&h->cond);
    pthread_mutex_destroy(&h->mu);
    free(h);
}
