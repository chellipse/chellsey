// std: c17
// `_Alignas` on objects with static storage duration: file-scope,
// tentative, block-scope static/extern, and _Thread_local objects take
// the requested alignment without changing their type's size, and
// redeclarations merge by maximum alignment (as gcc does); member
// alignment is covered in member_alignas.c.
int printf(const char *, ...);

_Alignas(16) int g1 = 7;
_Alignas(32) char g2 = 3;
_Alignas(16) int tentative;
static _Alignas(64) long gs = 9;
_Alignas(8) int arr[3] = {1, 2, 3};
_Alignas(8192) int big = 14;

/* a later declaration with a larger alignment raises the object's */
_Alignas(8) int ra;
_Alignas(32) int ra = 11;
int rb = 12;
_Alignas(64) extern int rb;
_Alignas(8) int rc = 13;
_Alignas(16) int rc;

_Alignas(16) _Thread_local int tv = 5;
_Thread_local _Alignas(32) char tc = 2;
_Alignas(64) _Thread_local long tt;

struct S {
    char c;
    _Alignas(16) int x;
};

int main(void) {
    static _Alignas(32) int local_static = 5;
    extern _Alignas(128) int ra;
    int fails = 0;
    if (((unsigned long)&g1 & 15UL) != 0) fails += 1;
    if (((unsigned long)&g2 & 31UL) != 0) fails += 2;
    if (((unsigned long)&tentative & 15UL) != 0) fails += 4;
    if (((unsigned long)&gs & 63UL) != 0) fails += 8;
    if (((unsigned long)&local_static & 31UL) != 0) fails += 16;
    if (((unsigned long)arr & 7UL) != 0) fails += 32;
    if (sizeof(g1) != sizeof(int) || sizeof(arr) != 3 * sizeof(int)) fails += 64;
    if (((unsigned long)&big & 8191UL) != 0) fails += 128;
    if (((unsigned long)&ra & 127UL) != 0) fails += 256;
    if (((unsigned long)&rb & 63UL) != 0) fails += 512;
    if (((unsigned long)&rc & 15UL) != 0) fails += 1024;
    if (((unsigned long)&tv & 15UL) != 0) fails += 2048;
    if (((unsigned long)&tc & 31UL) != 0) fails += 4096;
    if (((unsigned long)&tt & 63UL) != 0) fails += 8192;
    struct S s;
    if (((unsigned long)&s.x & 15UL) != 0) fails += 16384;
    if (sizeof(struct S) != 32) fails += 32768;
    printf("%d %d %d %d %d %d %d %d %d %d\n", g1, g2, gs, local_static, arr[2],
           big, ra, rb, rc, fails);
    return fails + g1 - 7 + g2 - 3 + gs - 9 + local_static - 5 + arr[2] - 3
         + big - 14 + ra - 11 + rb - 12 + rc - 13;
}
