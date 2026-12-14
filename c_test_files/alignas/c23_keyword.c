/* C23 `alignas` keyword spelling (in addition to `_Alignas`). */
int main(void) {
    alignas(32) int x = 7;
    alignas(long) char c = 3;
    if (((unsigned long)&x & 31UL) != 0) return 1;
    if (((unsigned long)&c & (alignof(long) - 1)) != 0) return 2;
    return (x + c == 10) ? 0 : 3;
}
