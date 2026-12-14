// gcc's `__builtin_` library functions lower to the plain library
// function of the same name: memory/string calls through `__builtin_`
// spellings, the arithmetic ones, allocation, and the stdio family.
static int calls;
static int f(void) {
    calls++;
    return 7;
}

int main(void) {
    char buf[16];
    char dst[16];
    __builtin_memcpy(dst, "abc", 3);
    if (dst[0] != 'a' || dst[2] != 'c') return 1;
    __builtin_memmove(dst + 1, dst, 2);
    if (dst[1] != 'a' || dst[2] != 'b') return 2;
    __builtin_memset(buf, 'x', 4);
    if (buf[3] != 'x') return 3;
    if (__builtin_memcmp("abc", "abc", 3) != 0) return 4;
    if (__builtin_strlen("hello") != 5) return 5;
    if (__builtin_strcmp("a", "b") >= 0) return 6;
    if (__builtin_strcpy(buf, "hi") != buf || buf[1] != 'i') return 7;
    if (__builtin_strncpy(buf, "xyz", 2) != buf || buf[2] != 'x') return 8;
    {
        const char *s = "abc";
        if (__builtin_strchr(s, 'b') != s + 1) return 9;
    }
    if (__builtin_strcat(buf, "!") != buf || buf[2] != '!') return 10;
    if (__builtin_abs(-3) != 3 || __builtin_labs(-4L) != 4L ||
        __builtin_llabs(-5LL) != 5LL) return 11;
    if (__builtin_abs(f()) != 7 || calls != 1) return 12;
    void *p = __builtin_malloc(10);
    if (!p) return 13;
    __builtin_free(p);
    p = __builtin_calloc(4, 8);
    if (!p) return 14;
    __builtin_free(p);
    __builtin_sprintf(buf, "%d-%s", 42, "x");
    if (buf[0] != '4' || buf[1] != '2' || buf[2] != '-' || buf[3] != 'x' || buf[4] != 0)
        return 15;
    if (__builtin_snprintf(buf, sizeof buf, "%c", 'z') != 1 || buf[0] != 'z') return 16;
    if (__builtin_puts("ok") < 0) return 17;
    if (__builtin_putchar(65) != 65) return 18;
    if (__builtin_printf("%d\n", 3) != 2) return 19;
    int (*fp)(const char *) = __builtin_puts;
    if (fp("via ptr") < 0) return 20;
    __builtin_exit(0);
    return 21;
}
