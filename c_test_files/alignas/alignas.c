/* `_Alignas` on local objects: natural, over-aligned up to 4096, type form,
   multiple specifiers (taking strictest), zero alignment, arrays, calls with
   stack arguments, and recursion with dynamically realigned frames. */

struct pair2 { int a; long b; };
struct pair2 make_pair2(void) { struct pair2 p = {3, 4}; return p; }

int sum9(int a, int b, int c, int d, int e, int f, int g, int h, int i) {
    _Alignas(64) int local = a + b + c + d + e + f + g + h + i;
    if (((unsigned long)&local & 63UL) != 0) return -1;
    return local;
}

int recurse(int n) {
    _Alignas(128) int buf[3];
    _Alignas(32) char c = (char)n;
    if (((unsigned long)buf & 127UL) != 0) return -100;
    if (((unsigned long)&c & 31UL) != 0) return -200;
    buf[0] = n;
    buf[1] = n * 2;
    buf[2] = n * 3;
    if (n <= 0) return buf[0] + buf[1] + buf[2] + c;
    int sub = recurse(n - 1);
    if (sub < 0) return sub;
    if (buf[0] != n || buf[1] != n * 2 || buf[2] != n * 3 || c != (char)n) return -300;
    return sub + buf[0];
}

int main(void) {
    int fails = 0;

    _Alignas(0) int a0 = 11;
    _Alignas(8) int a8 = 22;
    _Alignas(16) int a16 = 33;
    _Alignas(32) int a32 = 44;
    _Alignas(64) int a64 = 55;
    _Alignas(256) char a256 = 66;
    _Alignas(4096) long a4096 = 77;
    _Alignas(double) char ad = 88;
    _Alignas(2) _Alignas(64) int multi = 99;
    _Alignas(0) _Alignas(128) int arr[3];
    arr[0] = 1;
    arr[1] = 2;
    arr[2] = 3;

    /* Check actual runtime alignments */
    if (((unsigned long)&a8 & 7UL) != 0) fails += 1;
    if (((unsigned long)&a16 & 15UL) != 0) fails += 2;
    if (((unsigned long)&a32 & 31UL) != 0) fails += 4;
    if (((unsigned long)&a64 & 63UL) != 0) fails += 8;
    if (((unsigned long)&a256 & 255UL) != 0) fails += 16;
    if (((unsigned long)&a4096 & 4095UL) != 0) fails += 32;
    if (((unsigned long)&ad & (_Alignof(double) - 1)) != 0) fails += 64;
    if (((unsigned long)&multi & 63UL) != 0) fails += 128;
    if (((unsigned long)arr & 127UL) != 0) fails += 256;

    /* sizeof is unaffected by _Alignas */
    if (sizeof(a32) != sizeof(int)) fails += 1;
    if (sizeof(a256) != 1) fails += 1;
    if (sizeof(arr) != 3 * sizeof(int)) fails += 1;

    /* Multiple declarators sharing _Alignas */
    _Alignas(64) int m1 = 10, m2 = 20;
    if (((unsigned long)&m1 & 63UL) != 0) fails += 1;
    if (((unsigned long)&m2 & 63UL) != 0) fails += 1;

    /* Outgoing stack arguments + incoming stack arguments in realigned frames */
    int s = sum9(1, 2, 3, 4, 5, 6, 7, 8, 9);
    if (s != 45) fails += 1;

    /* Recursive calls with realigned frames */
    if (recurse(5) != 15) fails += 1;

    /* Values did not clobber one another across realigned/normal locals and calls */
    if (a0 != 11 || a8 != 22 || a16 != 33 || a32 != 44 || a64 != 55) fails += 1;
    if (a256 != 66 || a4096 != 77 || ad != 88 || multi != 99) fails += 1;
    if (m1 != 10 || m2 != 20 || arr[0] + arr[1] + arr[2] != 6) fails += 1;

    /* for-loop init with _Alignas */
    int loop_sum = 0;
    for (_Alignas(32) int i = 0; i < 4; i++) {
        if (((unsigned long)&i & 31UL) != 0) fails += 1;
        loop_sum += i;
    }
    if (loop_sum != 6) fails += 1;

    /* alignas on a struct local and on an array of structs */
    struct pair { int a; int b; };
    _Alignas(64) struct pair pr = {5, 6};
    if (((unsigned long)&pr & 63UL) != 0) fails += 1;
    if (pr.a != 5 || pr.b != 6) fails += 1;
    _Alignas(64) struct pair2 pr2 = make_pair2();
    if (((unsigned long)&pr2 & 63UL) != 0) fails += 1;
    if (pr2.a != 3 || pr2.b != 4) fails += 1;
    _Alignas(64) struct pair prs[2] = {{1, 2}, {3, 4}};
    if (((unsigned long)&prs & 63UL) != 0) fails += 1;
    if (prs[0].a != 1 || prs[1].b != 4) fails += 1;

    return fails;
}
