// SPDX-License-Identifier: MIT
#define _GNU_SOURCE
#define FUSE_USE_VERSION 312
#include <fuse.h>
#include <fuse_lowlevel.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdatomic.h>
#include <stdint.h>
#include <unistd.h>

struct metadata {
    int64_t directory, size, mtime;
};
// Rust Registration is repr(C) with this table first; pass its address back as context.
struct callbacks {
    void (*ready)(const void *);
    int (*lookup)(const void *, const char *, struct metadata *);
    int (*list)(const void *, const char *, void *);
    int (*open)(const void *, uint64_t);
    int (*read)(const void *, const char *, uint64_t, void *, size_t, int64_t);
    int (*release)(const void *, uint64_t);
    int writable;
    int (*begin)(const void *, const char *, uint64_t, int, int);
    int (*write)(const void *, uint64_t, const void *, size_t, int64_t);
    int (*truncate)(const void *, uint64_t, int64_t);
    int (*flush)(const void *, uint64_t);
    int (*mkdir)(const void *, const char *);
    int (*rename)(const void *, const char *, const char *, unsigned);
    int (*unlink)(const void *, const char *, int);
};
struct listing {
    void *buf;
    fuse_fill_dir_t fill;
};
static const struct callbacks *client(void) {
    return fuse_get_context()->private_data;
}
static void *init(struct fuse_conn_info *conn, struct fuse_config *cfg) {
    if (client()->writable && (conn->capable & FUSE_CAP_ATOMIC_O_TRUNC))
        conn->want |= FUSE_CAP_ATOMIC_O_TRUNC;
    cfg->attr_timeout = cfg->entry_timeout = client()->writable ? 0 : 1;
    cfg->negative_timeout = 0;
    client()->ready(client());
    return (void *)client();
}
static int attributes(const char *path, struct stat *st, struct fuse_file_info *fi) {
    (void)fi;
    struct metadata meta = {0};
    int rc = client()->lookup(client(), path, &meta);
    if (rc) return rc;
    *st = (struct stat){
        .st_mode = (meta.directory ? S_IFDIR | 0500 : S_IFREG | 0400)
                   | (client()->writable ? 0200 : 0),
        .st_uid = getuid(), .st_gid = getgid(),
        .st_nlink = meta.directory ? 2 : 1,
        .st_size = meta.size, .st_blocks = meta.size / 512 + !!(meta.size % 512),
        .st_blksize = 4096,
        .st_mtime = meta.mtime, .st_ctime = meta.mtime, .st_atime = meta.mtime
    };
    return 0;
}
int pd_emit(struct listing *dir, const char *name) {
    // Zero offsets let high-level libfuse handle pagination.
    return dir->fill(dir->buf, name, NULL, 0, 0);
}
static int entries(const char *path, void *buf, fuse_fill_dir_t fill, off_t off,
                   struct fuse_file_info *fi, enum fuse_readdir_flags flags) {
    (void)off; (void)fi; (void)flags;
    struct listing dir = {buf, fill};
    if (pd_emit(&dir, ".") || pd_emit(&dir, "..")) return -ENOMEM;
    return client()->list(client(), path, &dir);
}
static _Atomic uint64_t serial;
static int begin_file(const char *path, struct fuse_file_info *fi, int create) {
    int writing = create || (fi->flags & O_ACCMODE) != O_RDONLY ||
                  (fi->flags & (O_TRUNC | O_CREAT | O_APPEND));
    if (writing && !client()->writable) return -EROFS;
    fi->fh = ++serial;
    int rc = writing ? client()->begin(client(), path, fi->fh, fi->flags, create)
                     : client()->open(client(), fi->fh);
    if (rc) return rc;
    fi->keep_cache = 0;
    // Keep dirty bytes in PineDock's private file, not the kernel write cache.
    fi->direct_io = !!writing;
    return 0;
}
static int open_file(const char *path, struct fuse_file_info *fi) {
    return begin_file(path, fi, 0);
}
static int create_file(const char *path, mode_t mode, struct fuse_file_info *fi) {
    (void)mode;
    // Keep zero for open and a positive value for creation (old bridges
    // used 1). The caller is a hint for editor scratch names, not a grant.
    pid_t pid = fuse_get_context()->pid;
    return begin_file(path, fi, pid > 1 ? pid : 1);
}
static int write_file(const char *path, const char *buf, size_t size, off_t off,
                      struct fuse_file_info *fi) {
    (void)path;
    if (!client()->writable) return -EROFS;
    if (off < 0 || size > INT_MAX) return -EINVAL;
    return size ? client()->write(client(), fi->fh, buf, size, off) : 0;
}
static int flush_file(const char *path, struct fuse_file_info *fi) {
    (void)path;
    return client()->writable ? client()->flush(client(), fi->fh) : 0;
}
static int sync_file(const char *path, int data, struct fuse_file_info *fi) {
    (void)data;
    return flush_file(path, fi);
}
static int resize_file(const char *path, off_t size, struct fuse_file_info *fi) {
    if (!client()->writable) return -EROFS;
    if (size < 0) return -EINVAL;
    if (fi) return client()->truncate(client(), fi->fh, size);
    // truncate(2) without an open handle is a complete edit in itself.
    uint64_t id = ++serial;
    int rc = client()->begin(client(), path, id, O_WRONLY, 0);
    if (rc) return rc;
    rc = client()->truncate(client(), id, size);
    if (!rc) rc = client()->flush(client(), id);
    client()->release(client(), id);
    return rc;
}
// GIO explicitly applies 0600 to trash metadata. Acknowledge only the
// exact permissions the mount already enforces, never a real mode change.
static int same_mode(const char *path, mode_t mode, struct fuse_file_info *fi) {
    if (!client()->writable) return -EROFS;
    struct stat st;
    int rc = attributes(path, &st, fi);
    if (rc) return rc;
    return (mode & 07777) == (st.st_mode & 07777) ? 0 : -EPERM;
}
static int make_dir(const char *path, mode_t mode) {
    (void)mode;
    return client()->writable ? client()->mkdir(client(), path) : -EROFS;
}
static int move_file(const char *from, const char *to, unsigned flags) {
    return client()->writable ? client()->rename(client(), from, to, flags) : -EROFS;
}
static int unlink_file(const char *path) {
    return client()->writable ? client()->unlink(client(), path, 0) : -EROFS;
}
static int remove_dir(const char *path) {
    return client()->writable ? client()->unlink(client(), path, 1) : -EROFS;
}
static int read_file(const char *path, char *buf, size_t size, off_t off,
                     struct fuse_file_info *fi) {
    if (off < 0 || size > INT_MAX) return -EINVAL;
    return size ? client()->read(client(), path, fi->fh, buf, size, off) : 0;
}
static int release_file(const char *path, struct fuse_file_info *fi) {
    (void)path;
    return client()->release(client(), fi->fh);
}
static const struct fuse_operations ops = {
    .init = init, .getattr = attributes, .readdir = entries,
    .open = open_file, .read = read_file, .release = release_file,
    .create = create_file, .write = write_file, .truncate = resize_file,
    .flush = flush_file, .fsync = sync_file, .mkdir = make_dir, .rename = move_file,
    .unlink = unlink_file, .rmdir = remove_dir, .chmod = same_mode
};
struct fuse *pd_mount_v5(const char *path, const struct callbacks *cb) {
    char *argv[] = {"PineDock", "-o",
        cb->writable ? "rw,nodev,nosuid,noexec,default_permissions,fsname=PineDock,subtype=pinedock"
                     : "ro,nodev,nosuid,noexec,default_permissions,fsname=PineDock,subtype=pinedock", NULL};
    struct fuse_args args = FUSE_ARGS_INIT(3, argv);
    struct fuse *f = fuse_new(&args, &ops, sizeof ops, (void *)cb);
    fuse_opt_free_args(&args);
    if (f && fuse_mount(f, path)) {
        fuse_destroy(f);
        return NULL;
    }
    return f;
}
int pd_loop(struct fuse *f) {
    struct fuse_loop_config *cfg = fuse_loop_cfg_create();
    if (!cfg) return -ENOMEM;
    fuse_loop_cfg_set_max_threads(cfg, 4);
    int rc = fuse_loop_mt(f, cfg);
    fuse_loop_cfg_destroy(cfg);
    return rc;
}
void pd_stop(struct fuse *f) {
    fuse_exit(f);
#if FUSE_MINOR_VERSION < 18
    // Earlier libfuse only sets the exit flag. Unmount to wake idle workers.
    fuse_unmount(f);
#endif
}
void pd_close(struct fuse *f) {
    if (fuse_session_fd(fuse_get_session(f)) >= 0) fuse_unmount(f);
    fuse_destroy(f);
}
