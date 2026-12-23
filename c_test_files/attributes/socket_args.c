#define _GNU_SOURCE
#include <sys/socket.h>
#include <arpa/inet.h>

int main(void)
{
    struct sockaddr_in addr = { .sin_family = AF_INET };
    socklen_t len = sizeof addr;
    /* Exercise both transparent typedefs without allocating a socket. */
    if (bind(-1, &addr, len) != -1) return 1;
    if (getsockname(-1, &addr, &len) != -1) return 2;
    return 0;
}
