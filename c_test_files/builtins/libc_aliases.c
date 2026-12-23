// std: gnu17

#include <stdint.h>

int main(void) {
    char text[] = "abracadabra";
    char buf[sizeof text];
    __builtin_bzero(buf, sizeof buf);
    __builtin_bcopy(text, buf, sizeof text);
    if (__builtin_bcmp(text, buf, sizeof text) != 0 ||
        __builtin_memchr(buf, 'c', sizeof buf) != buf + 4 ||
        __builtin_strncmp(buf, "abr", 3) != 0 ||
        __builtin_strnlen(buf, 5) != 5 ||
        __builtin_strrchr(buf, 'b') != buf + 8 ||
        __builtin_index(buf, 'b') != buf + 1 ||
        __builtin_rindex(buf, 'a') != buf + 10 ||
        __builtin_strstr(buf, "cada") != buf + 4 ||
        __builtin_strpbrk(buf, "dc") != buf + 4 ||
        __builtin_strspn(buf, "abr") != 4 ||
        __builtin_strcspn(buf, "cd") != 4)
        return 1;

    char *a = __builtin_strdup(text);
    char *b = __builtin_strndup(text, 3);
    void *c = __builtin_aligned_alloc(64, 64);
    if (!a || !b || !c || (uintptr_t)c % 64)
        return 2;
    char *larger = __builtin_realloc(a, 64);
    if (!larger)
        return 3;
    int wrong = __builtin_strcmp(larger, text) || __builtin_strcmp(b, "abr");
    __builtin_free(larger);
    __builtin_free(b);
    __builtin_free(c);
    return wrong;
}
