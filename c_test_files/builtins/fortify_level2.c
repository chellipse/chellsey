// std: gnu17
// flags: -O2 -D_FORTIFY_SOURCE=2
#include <stdio.h>
#include <string.h>

#if defined _FORTIFY_SOURCE && __USE_FORTIFY_LEVEL != 2
#error expected glibc fortify level 2
#endif

static inline __attribute__((always_inline))
size_t field_bytes(const void *p)
{
    return __builtin_object_size(p, 1);
}

int main(void)
{
    struct {
        char text[8];
        char next[12];
    } message;
    strcpy(message.text, "hello");
    int n = snprintf(message.next, sizeof message.next, "%s %d", message.text, 42);
    puts(message.next);
    /* A four-byte write fits at the first address and exceeds the last two.
       Query all three addresses without writing through them. */
    printf("%d: %zu %zu %zu\n", n, field_bytes(message.text),
           field_bytes(&message.text[7]), field_bytes(message.text + sizeof message.text));
    return 0;
}
