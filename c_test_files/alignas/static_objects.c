// std: c17
// `_Alignas` on objects with static storage duration: file-scope,
// tentative, and block-scope static objects take the requested
// alignment without changing their type's size; member alignment is
// covered in member_alignas.c.
int printf(const char *, ...);

_Alignas(16) int g1 = 7;
_Alignas(32) char g2 = 3;
_Alignas(16) int tentative;
static _Alignas(64) long gs = 9;
_Alignas(8) int arr[3] = {1, 2, 3};

struct S {
    char c;
    _Alignas(16) int x;
};

int main(void) {
    static _Alignas(32) int local_static = 5;
    int fails = 0;
    if (((unsigned long)&g1 & 15UL) != 0) fails += 1;
    if (((unsigned long)&g2 & 31UL) != 0) fails += 2;
    if (((unsigned long)&tentative & 15UL) != 0) fails += 4;
    if (((unsigned long)&gs & 63UL) != 0) fails += 8;
    if (((unsigned long)&local_static & 31UL) != 0) fails += 16;
    if (((unsigned long)arr & 7UL) != 0) fails += 32;
    if (sizeof(g1) != sizeof(int) || sizeof(arr) != 3 * sizeof(int)) fails += 64;
    struct S s;
    if (((unsigned long)&s.x & 15UL) != 0) fails += 128;
    if (sizeof(struct S) != 32) fails += 256;
    printf("%d %d %d %d %d %d\n", g1, g2, gs, local_static, arr[2], fails);
    return fails + g1 - 7 + g2 - 3 + gs - 9 + local_static - 5 + arr[2] - 3;
}
