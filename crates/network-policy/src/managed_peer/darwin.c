// Use the SDK's libproc layouts; they are not exposed in full by Rust's libc crate.
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <libproc.h>
#include <poll.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/event.h>
#include <sys/proc_info.h>
#include <unistd.h>

int kw_watch_engine(int pid) {
    int watch = kqueue();
    if (watch < 0) return -1;
    struct kevent change;
    EV_SET(&change, (uintptr_t)pid, EVFILT_PROC, EV_ADD | EV_ONESHOT, NOTE_EXIT, 0, NULL);
    if (fcntl(watch, F_SETFD, FD_CLOEXEC) < 0 || kevent(watch, &change, 1, NULL, 0, NULL) < 0) {
        int saved = errno;
        close(watch);
        errno = saved;
        return -1;
    }
    return watch;
}

// The exit event stays pending: a later process with the same PID can never pass.
static int alive(int watch) {
    struct pollfd fd = { .fd = watch, .events = POLLIN };
    return poll(&fd, 1, 0) == 0;
}

int kw_engine_owns_connection(int pid, int watch, uint16_t server, uint16_t client) {
    if (!alive(watch)) return 0;
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (bytes <= 0 || bytes > 16 * 1024 * 1024) return 0;
    bytes += 32 * sizeof(struct proc_fdinfo);
    struct proc_fdinfo *fds = malloc(bytes);
    if (!fds) return -1;
    int used = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, bytes);
    int owns = 0;
    for (int i = 0; i < used / (int)sizeof(*fds); ++i) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
        struct socket_fdinfo socket;
        if (proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO, &socket, sizeof(socket)) != sizeof(socket)) continue;
        if (socket.psi.soi_kind != SOCKINFO_TCP) continue;
        const struct tcp_sockinfo *tcp = &socket.psi.soi_proto.pri_tcp;
        const struct in_sockinfo *ip = &tcp->tcpsi_ini;
        if (tcp->tcpsi_state == TSI_S_ESTABLISHED && (ip->insi_vflag & INI_IPV4)
                && ip->insi_laddr.ina_46.i46a_addr4.s_addr == htonl(INADDR_LOOPBACK)
                && ip->insi_faddr.ina_46.i46a_addr4.s_addr == htonl(INADDR_LOOPBACK)
                && ntohs((uint16_t)ip->insi_lport) == server && ntohs((uint16_t)ip->insi_fport) == client) {
            owns = 1;
            break;
        }
    }
    free(fds);
    return owns && alive(watch);
}
