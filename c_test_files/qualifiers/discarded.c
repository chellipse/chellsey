/* Discarding top-level pointee qualifiers (`const char *` to `char *`)
   is a constraint violation gcc only warns about
   (-Wdiscarded-qualifiers; an error under -pedantic-errors): the
   conversion is accepted in initialization, assignment, argument
   passing, and return. Reading through the result is fine here; the
   pointees are never written through the unqualified pointer. */
#include <stdio.h>
#include <string.h>

static int len_of(char *p) { return (int)strlen(p); }
static char *identity(const char *p) { return p; }
static volatile int *volatile_arg(volatile int *p) { return p; }

typedef int A[3];

int main(void) {
    const char *s = "hello";
    char *p = s; /* initialization */
    char *q;
    q = s; /* assignment */
    int n = len_of(s); /* argument 1 */
    char *r = identity(s); /* return */
    volatile int v = 7;
    volatile int *vp = &v;
    int *ip = vp; /* volatile discard, initialization */
    int *ip2;
    ip2 = volatile_arg(vp); /* volatile discard, return */
    const void *cv = "hi";
    char *hp = (char *)cv;
    void *vdp = s; /* const char * to void * */
    const A ca = {10, 20, 30};
    int *ap = ca; /* typedef'd const array decays to int * */
    char *tp = (1 ? p : q); /* conditional result keeps const-pointee type */
    printf("%d %d %d %d %d %s %s %d %d\n", n, p == q, r == s, *ip, *ip2,
           p, hp, (int)(vdp != 0), ap[1] + *tp);
    return 0;
}
