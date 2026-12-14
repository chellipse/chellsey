// gcc's predefined x86-64-linux-gnu target macros on LP64: the
// `__*_TYPE__` spellings usable in declarations, the `__SIZEOF_*__` and
// limit values, byte order, target identity, and the absence of
// `__CHAR_UNSIGNED__` (plain char is signed here).
typedef __SIZE_TYPE__ my_size;
typedef __PTRDIFF_TYPE__ my_ptrdiff;
typedef __WCHAR_TYPE__ my_wchar;
typedef __WINT_TYPE__ my_wint;
typedef __INTMAX_TYPE__ my_intmax;
typedef __UINTMAX_TYPE__ my_uintmax;
typedef __INTPTR_TYPE__ my_intptr;
typedef __UINTPTR_TYPE__ my_uintptr;
typedef __CHAR16_TYPE__ my_char16;
typedef __CHAR32_TYPE__ my_char32;
typedef __INT8_TYPE__ my_i8;
typedef __INT16_TYPE__ my_i16;
typedef __INT32_TYPE__ my_i32;
typedef __INT64_TYPE__ my_i64;
typedef __UINT8_TYPE__ my_u8;
typedef __UINT16_TYPE__ my_u16;
typedef __UINT32_TYPE__ my_u32;
typedef __UINT64_TYPE__ my_u64;
typedef __INT_LEAST8_TYPE__ my_li8;
typedef __INT_FAST64_TYPE__ my_fi64;
typedef __UINT_FAST64_TYPE__ my_fu64;
typedef __CHAR8_TYPE__ my_char8;

#ifdef __CHAR_UNSIGNED__
#error plain char is signed here
#endif

_Static_assert(sizeof(my_size) == __SIZEOF_SIZE_T__, "size_t width");
_Static_assert(sizeof(my_size) == sizeof(unsigned long), "size_t is unsigned long");
_Static_assert(sizeof(my_ptrdiff) == __SIZEOF_PTRDIFF_T__, "ptrdiff width");
_Static_assert(sizeof(my_ptrdiff) == sizeof(long), "ptrdiff is long");
_Static_assert(sizeof(my_wchar) == __SIZEOF_WCHAR_T__, "wchar width");
_Static_assert(sizeof(my_wint) == __SIZEOF_WINT_T__, "wint width");
_Static_assert(sizeof(my_intmax) == 8 && sizeof(my_uintmax) == 8, "intmax width");
_Static_assert(sizeof(my_intptr) == 8 && sizeof(my_uintptr) == 8, "intptr width");
_Static_assert(sizeof(my_char16) == 2 && sizeof(my_char32) == 4, "char16/32 width");
_Static_assert(sizeof(my_char8) == 1, "char8 width");
_Static_assert(sizeof(my_i8) == 1 && sizeof(my_i16) == 2 && sizeof(my_i32) == 4 &&
               sizeof(my_i64) == 8, "signed widths");
_Static_assert(sizeof(my_u8) == 1 && sizeof(my_u16) == 2 && sizeof(my_u32) == 4 &&
               sizeof(my_u64) == 8, "unsigned widths");
_Static_assert(sizeof(my_li8) == 1 && sizeof(my_fi64) == 8 && sizeof(my_fu64) == 8,
               "least/fast widths");
_Static_assert(__SIZEOF_SHORT__ == 2 && __SIZEOF_INT__ == 4 && __SIZEOF_LONG__ == 8 &&
               __SIZEOF_LONG_LONG__ == 8 && __SIZEOF_FLOAT__ == 4 &&
               __SIZEOF_DOUBLE__ == 8 && __SIZEOF_LONG_DOUBLE__ == 16 &&
               __SIZEOF_POINTER__ == 8, "SIZEOF family");
_Static_assert(__CHAR_BIT__ == 8, "char bits");
_Static_assert(__FLT_MANT_DIG__ == 24 && __DBL_MANT_DIG__ == 53 &&
               __LDBL_MANT_DIG__ == 64, "mantissas");
_Static_assert(__FLT_RADIX__ == 2 && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__ &&
               __ORDER_LITTLE_ENDIAN__ == 1234 && __ORDER_BIG_ENDIAN__ == 4321, "order");

int main(void) {
    my_size sz = 3;
    my_ptrdiff pd = -2;
    if (sz + (my_size)pd != 1) return 1;
    if (__SCHAR_MAX__ != 127 || __SHRT_MAX__ != 32767 || __INT_MAX__ != 2147483647) return 2;
    if (__LONG_MAX__ != 9223372036854775807L) return 3;
    if (__LONG_LONG_MAX__ != 9223372036854775807LL) return 4;
    if (__SIZE_MAX__ != 18446744073709551615UL) return 5;
    if (__PTRDIFF_MAX__ != 9223372036854775807L) return 6;
    if (__INTMAX_MAX__ != 9223372036854775807L) return 7;
    if (__UINTMAX_MAX__ != 18446744073709551615UL) return 8;
    if (__INTPTR_MAX__ != 9223372036854775807L) return 9;
    if (__WCHAR_MAX__ != 2147483647 || __WCHAR_MIN__ != -2147483647 - 1) return 10;
    if (__INT8_MAX__ != 127 || __INT16_MAX__ != 32767 || __INT32_MAX__ != 2147483647 ||
        __INT64_MAX__ != 9223372036854775807L) return 11;
    if (__UINT8_MAX__ != 255 || __UINT16_MAX__ != 65535 ||
        __UINT32_MAX__ != 4294967295U || __UINT64_MAX__ != 18446744073709551615UL) return 12;
    if (__INT_LEAST8_MAX__ != 127 || __INT_FAST64_MAX__ != 9223372036854775807L ||
        __UINT_FAST8_MAX__ != 255) return 13;
    if (__INT8_C(5) != 5 || __INT32_C(5) != 5 || __INT64_C(5) != 5L) return 14;
    if (__UINT8_C(5) != 5 || __UINT32_C(5) != 5U || __UINT64_C(5) != 5UL) return 15;
    if (__INTMAX_C(5) != 5L || __UINTMAX_C(5) != 5UL) return 16;
    if (!(sizeof(__INT64_C(1)) == sizeof(long) &&
          sizeof(__UINT64_C(1)) == sizeof(unsigned long) &&
          sizeof(__UINT32_C(1)) == sizeof(unsigned int))) return 17;
#if defined(__x86_64__) && defined(__x86_64) && defined(__amd64__) && defined(__amd64) && \
    defined(__linux__) && defined(__linux) && defined(__unix__) && defined(__unix) && \
    defined(__gnu_linux__) && defined(__ELF__) && defined(__LP64__) && defined(_LP64)
#else
    return 18;
#endif
#ifdef __STRICT_ANSI__
    return 19;
#endif
#if defined(linux) && defined(unix)
#else
    return 20;
#endif
    if (__FLT_MAX__ <= 0 || __DBL_EPSILON__ <= 0 || __LDBL_MANT_DIG__ != 64) return 21;
    if (__FLT_MIN_EXP__ != -125 || __DBL_MAX_EXP__ != 1024 ||
        __LDBL_MIN_EXP__ != -16381) return 22;
    if ((double)__FLT_EPSILON__ <= 0 || __DBL_MIN__ <= 0 || __LDBL_MAX__ <= 0) return 23;
    return 0;
}
