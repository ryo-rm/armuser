// A program that reaches a server by its name, as a program of a distribution does: getaddrinfo of the C library, then a connection to the
// addresses it gave, in its order, until one is made. Unlike the other guest of this directory it is linked against a C library, the musl of the
// pinned Alpine package, by packages/linux/test/resolve.test.ts: the resolver under test is the library's.
//   resolve NAME PORT   prints each address, connects, sends a line, ends its writing and prints the answer.
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static const char *text_of(const struct addrinfo *a, char *out, size_t n) {
  const void *address = a->ai_family == AF_INET ? (const void *)&((const struct sockaddr_in *)a->ai_addr)->sin_addr : (const void *)&((const struct sockaddr_in6 *)a->ai_addr)->sin6_addr;
  return inet_ntop(a->ai_family, address, out, (socklen_t)n);
}

int main(int argc, char **argv) {
  if (argc < 3) return 64;
  struct addrinfo hints = { .ai_socktype = SOCK_STREAM }, *list = 0;
  int e = getaddrinfo(argv[1], argv[2], &hints, &list);
  if (e != 0) {
    printf("getaddrinfo: %s\n", gai_strerror(e));
    return 1;
  }
  char text[64];
  for (const struct addrinfo *a = list; a; a = a->ai_next) printf("address %s\n", text_of(a, text, sizeof text));
  for (const struct addrinfo *a = list; a; a = a->ai_next) {
    int s = socket(a->ai_family, a->ai_socktype, a->ai_protocol);
    if (s < 0 || connect(s, a->ai_addr, a->ai_addrlen) != 0) {
      printf("connect to %s: %s\n", text_of(a, text, sizeof text), strerror(errno));
      if (s >= 0) close(s);
      continue;
    }
    static const char line[] = "hello by name\n";
    char answer[64];
    write(s, line, sizeof line - 1);
    shutdown(s, SHUT_WR);
    ssize_t got = read(s, answer, sizeof answer);
    printf("answer %.*s", got > 0 ? (int)got : 0, answer);
    close(s);
    freeaddrinfo(list);
    return 0;
  }
  freeaddrinfo(list);
  return 2;
}
