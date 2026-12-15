/*
 * loopback-bind.so: preloaded (LD_PRELOAD) into rave-office-convert in the
 * all-in-one image, so that it listens on 127.0.0.1 only. The converter binds
 * the wildcard address (0.0.0.0) and has no setting for another one; in its
 * own container (deploy/stack/compose.convert.yml) a network of its own keeps
 * it private, here it shares the container's addresses with IMAPS and Rave.
 *
 * A bind() to the IPv4 wildcard becomes a bind() to 127.0.0.1, one to the
 * IPv6 wildcard a bind() to ::1; every other bind() is left as it is. Remove
 * this once the converter can be told where to listen.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <netinet/in.h>
#include <string.h>
#include <sys/socket.h>

int bind(int fd, const struct sockaddr *addr, socklen_t len)
{
	static int (*real_bind)(int, const struct sockaddr *, socklen_t);
	if (!real_bind)
		real_bind = (int (*)(int, const struct sockaddr *, socklen_t))dlsym(RTLD_NEXT, "bind");

	if (addr && addr->sa_family == AF_INET && len >= (socklen_t)sizeof(struct sockaddr_in)) {
		struct sockaddr_in a;
		memcpy(&a, addr, sizeof a);
		if (a.sin_addr.s_addr == htonl(INADDR_ANY)) {
			a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
			return real_bind(fd, (const struct sockaddr *)&a, sizeof a);
		}
	} else if (addr && addr->sa_family == AF_INET6 && len >= (socklen_t)sizeof(struct sockaddr_in6)) {
		struct sockaddr_in6 a;
		memcpy(&a, addr, sizeof a);
		if (IN6_IS_ADDR_UNSPECIFIED(&a.sin6_addr)) {
			a.sin6_addr = in6addr_loopback;
			return real_bind(fd, (const struct sockaddr *)&a, sizeof a);
		}
	}
	return real_bind(fd, addr, len);
}
