// std: c17
typedef __signed__ char signed_byte;
typedef __signed int signed_word;

static __inline signed_word load(__const signed_byte * __restrict p) {
    return *p;
}

static __inline__ signed_word load_volatile(__const__ __volatile__ signed_byte * __restrict__ p) {
    return *p;
}

_Static_assert(_Generic((signed_byte)0, signed char: 1, default: 0), "signed char");
_Static_assert(_Generic((signed_word)0, signed int: 1, default: 0), "signed int");
_Static_assert(__alignof(signed_word) == __alignof__(int), "same alignment");

int main(void) {
    signed_byte byte = -7;
    __volatile signed_byte volatile_byte = -13;
    return load(&byte) != -7 || load_volatile(&volatile_byte) != -13;
}
