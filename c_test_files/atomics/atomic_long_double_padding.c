// std: c17
#include <complex.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>

typedef long double _Complex complex_long_double;
static _Atomic long double scalar = 1.0L;
static _Atomic complex_long_double pair = 2.0L + 3.0L * I;

static int zero_padding(const void *object, size_t parts)
{
    const unsigned char *bytes = object;
    for (size_t i = 0; i < parts; ++i)
        for (size_t j = 10; j < 16; ++j)
            if (bytes[16 * i + j] != 0)
                return 0;
    return 1;
}

static void dirty_padding(void *object, size_t parts)
{
    unsigned char *bytes = object;
    for (size_t i = 0; i < parts; ++i)
        memset(bytes + 16 * i + 10, 0x5a, 6);
}

int main(void)
{
    // GCC emits zero padding in static initializers at -O0 and -O2.
    // GCC's scalar __atomic_load can copy back through an x87 store.
    // A single-threaded memcpy keeps all sixteen bytes of that object.
    long double expected;
    complex_long_double z;
    memcpy(&expected, &scalar, sizeof expected);
    __atomic_load(&pair, &z, __ATOMIC_RELAXED);
    printf("%d %d\n", zero_padding(&expected, 1), zero_padding(&z, 2));

    // A mismatch in padding alone fails and copies the observed bytes back.
    dirty_padding(&expected, 1);
    int first = atomic_compare_exchange_strong(&scalar, &expected, 4.0L);
    int observed = expected == 1.0L && zero_padding(&expected, 1);
    int second = atomic_compare_exchange_strong(&scalar, &expected, 4.0L);
    printf("%d %d %d %Lg\n", first, observed, second, atomic_load(&scalar));

    dirty_padding(&z, 2);
    first = atomic_compare_exchange_strong(&pair, &z, 5.0L + 6.0L * I);
    observed = creall(z) == 2.0L && cimagl(z) == 3.0L && zero_padding(&z, 2);
    second = atomic_compare_exchange_strong(&pair, &z, 5.0L + 6.0L * I);
    printf("%d %d %d\n", first, observed, second);

    // Runtime value writes can have unspecified padding. Verify their
    // values and exercise compound assignment after a bytewise store.
    long double dirty = 7.0L;
    dirty_padding(&dirty, 1);
    _Atomic long double local = dirty;
    atomic_store(&scalar, dirty);
    printf("%Lg %Lg\n", atomic_load(&local), atomic_load(&scalar));
    memcpy(&scalar, &dirty, sizeof dirty);
    scalar += 0.5L;
    printf("%Lg\n", atomic_load(&scalar));

    complex_long_double replacement = 8.0L + 9.0L * I;
    dirty_padding(&replacement, 2);
    z = atomic_exchange(&pair, replacement);
    printf("%Lg %Lg\n", creall(z), cimagl(z));
    __atomic_store(&pair, &replacement, __ATOMIC_RELAXED);
    __atomic_load(&pair, &z, __ATOMIC_RELAXED);
    printf("%d\n", memcmp(&z, &replacement, sizeof z) == 0);
    pair += 1.0L - 2.0L * I;
    z = atomic_load(&pair);
    printf("%Lg %Lg\n", creall(z), cimagl(z));
}
