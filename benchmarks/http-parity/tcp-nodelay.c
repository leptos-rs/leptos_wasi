#define _GNU_SOURCE
#include <dlfcn.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <sys/socket.h>

static int configure(int fd) {
    if (fd >= 0) {
        int enabled = 1;
        setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &enabled, sizeof(enabled));
    }
    return fd;
}

int accept4(int fd, struct sockaddr *address, socklen_t *length, int flags) {
    int (*original)(int, struct sockaddr *, socklen_t *, int) =
        dlsym(RTLD_NEXT, "accept4");
    return configure(original(fd, address, length, flags));
}

int accept(int fd, struct sockaddr *address, socklen_t *length) {
    int (*original)(int, struct sockaddr *, socklen_t *) =
        dlsym(RTLD_NEXT, "accept");
    return configure(original(fd, address, length));
}
