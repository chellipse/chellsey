// Pointers to integer types differing only in signedness convert as an
// assignment, argument, or return (gcc's `-Wpointer-sign`, a pedantic
// warning), and distinct pointer types compare by address (gcc's
// always-on distinct-pointer warning). Values read through the other
// signedness stay representable in both, and every pointer compared
// relationally addresses the same array. Returns 0.

int read_unsigned(unsigned int *p) { return (int)*p; }
int read_int(int *p) { return *p; }
unsigned int *give_unsigned(int *p) { return p; }
int *give_int(unsigned int *p) { return p; }

struct B { int x; };

int f(void) { return 1; }
long g(int x) { return x; }

int main(void) {
    int arr[4] = {10, 20, 30, 40};
    int *ip = arr;
    unsigned int *up = ip;
    if (*up != 10 || read_unsigned(ip) != 10 || read_int(up) != 10) return 1;
    if (give_unsigned(ip) != up || give_int(up) != ip) return 2;
    *up = 11;
    if (arr[0] != 11) return 3;
    ip = up;
    if (ip != arr) return 4;

    const int *cip = up;
    const unsigned int *cup = cip;
    if (*cip != 11 || *cup != 11) return 5;

    char c = 65;
    unsigned char *ucp = &c;
    signed char *scp = ucp;
    char *cp2 = scp;
    if (*ucp != 65 || *scp != 65 || *cp2 != 65) return 6;
    *scp = 66;
    if (c != 66) return 7;

    short s = 7;
    unsigned short *usp = &s;
    short *sp2 = usp;
    if (*usp != 7 || *sp2 != 7) return 8;

    long l = 8;
    unsigned long *ulp = &l;
    long *lp2 = ulp;
    if (*ulp != 8 || *lp2 != 8) return 9;

    long long ll = 9;
    unsigned long long *ullp = &ll;
    long long *llp2 = ullp;
    if (*ullp != 9 || *llp2 != 9) return 10;

    _Atomic int ax = 12;
    _Atomic unsigned int *aup = &ax;
    if (aup == 0) return 11;

    // sign-mismatched comparisons: the array's own element addresses
    unsigned int *up1 = arr + 1;
    unsigned int *up2 = arr + 2;
    if (!(ip == up) || !(ip != up1) || !(ip < up1) || !(ip <= up)) return 12;
    if (!((arr + 2) > up1) || !((arr + 1) >= up1)) return 13;
    if (up1 == arr + 2 || up1 != arr + 1) return 14;

    // otherwise-incompatible pointer comparisons by address
    long *lp = (long *)(arr + 1);
    float *fp = (float *)(arr + 1);
    struct B *bp = (struct B *)(arr + 1);
    if (!(up1 == lp) || (up1 < lp) || !(up1 <= fp) || (fp != bp)) return 15;
    if (!(arr + 1 < (void *)(arr + 2)) || !((void *)(arr + 1) == up1)) return 16;
    int **ipp = &ip;
    unsigned int **upp = (unsigned int **)&ip;
    if ((ipp == &ip) != 1 || ipp != upp) return 17;

    // function pointers of distinct types compare by address
    if (f == g) return 18;
    if (f != (int (*)(void))f) return 19;

    return 0;
}
