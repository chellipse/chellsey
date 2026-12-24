/* <stdint.h>: exact-width, least-width and fastest integer types with
   their limits and constant macros, spelled through the target's
   predefined __INTn_TYPE__/__INTn_MAX__/__INTn_C family. */
#ifndef _CHELLSEY_STDINT_H
#define _CHELLSEY_STDINT_H

typedef __INT8_TYPE__ int8_t;
typedef __INT16_TYPE__ int16_t;
typedef __INT32_TYPE__ int32_t;
typedef __INT64_TYPE__ int64_t;
typedef __UINT8_TYPE__ uint8_t;
typedef __UINT16_TYPE__ uint16_t;
typedef __UINT32_TYPE__ uint32_t;
typedef __UINT64_TYPE__ uint64_t;

typedef __INT_LEAST8_TYPE__ int_least8_t;
typedef __INT_LEAST16_TYPE__ int_least16_t;
typedef __INT_LEAST32_TYPE__ int_least32_t;
typedef __INT_LEAST64_TYPE__ int_least64_t;
typedef __UINT_LEAST8_TYPE__ uint_least8_t;
typedef __UINT_LEAST16_TYPE__ uint_least16_t;
typedef __UINT_LEAST32_TYPE__ uint_least32_t;
typedef __UINT_LEAST64_TYPE__ uint_least64_t;

typedef __INT_FAST8_TYPE__ int_fast8_t;
typedef __INT_FAST16_TYPE__ int_fast16_t;
typedef __INT_FAST32_TYPE__ int_fast32_t;
typedef __INT_FAST64_TYPE__ int_fast64_t;
typedef __UINT_FAST8_TYPE__ uint_fast8_t;
typedef __UINT_FAST16_TYPE__ uint_fast16_t;
typedef __UINT_FAST32_TYPE__ uint_fast32_t;
typedef __UINT_FAST64_TYPE__ uint_fast64_t;

typedef __INTPTR_TYPE__ intptr_t;
typedef __UINTPTR_TYPE__ uintptr_t;
typedef __INTMAX_TYPE__ intmax_t;
typedef __UINTMAX_TYPE__ uintmax_t;

#ifndef INT8_MIN
#define INT8_MIN (-__INT8_MAX__ - 1)
#endif
#ifndef INT16_MIN
#define INT16_MIN (-__INT16_MAX__ - 1)
#endif
#ifndef INT32_MIN
#define INT32_MIN (-__INT32_MAX__ - 1)
#endif
#ifndef INT64_MIN
#define INT64_MIN (-__INT64_MAX__ - 1)
#endif
#ifndef UINT8_MAX
#define UINT8_MAX __UINT8_MAX__
#endif
#ifndef UINT16_MAX
#define UINT16_MAX __UINT16_MAX__
#endif
#ifndef UINT32_MAX
#define UINT32_MAX __UINT32_MAX__
#endif
#ifndef UINT64_MAX
#define UINT64_MAX __UINT64_MAX__
#endif

#ifndef INT_LEAST8_MIN
#define INT_LEAST8_MIN (-__INT_LEAST8_MAX__ - 1)
#endif
#ifndef INT_LEAST16_MIN
#define INT_LEAST16_MIN (-__INT_LEAST16_MAX__ - 1)
#endif
#ifndef INT_LEAST32_MIN
#define INT_LEAST32_MIN (-__INT_LEAST32_MAX__ - 1)
#endif
#ifndef INT_LEAST64_MIN
#define INT_LEAST64_MIN (-__INT_LEAST64_MAX__ - 1)
#endif
#ifndef UINT_LEAST8_MAX
#define UINT_LEAST8_MAX __UINT_LEAST8_MAX__
#endif
#ifndef UINT_LEAST16_MAX
#define UINT_LEAST16_MAX __UINT_LEAST16_MAX__
#endif
#ifndef UINT_LEAST32_MAX
#define UINT_LEAST32_MAX __UINT_LEAST32_MAX__
#endif
#ifndef UINT_LEAST64_MAX
#define UINT_LEAST64_MAX __UINT_LEAST64_MAX__
#endif

#ifndef INT_FAST8_MIN
#define INT_FAST8_MIN (-__INT_FAST8_MAX__ - 1)
#endif
#ifndef INT_FAST16_MIN
#define INT_FAST16_MIN (-__INT_FAST16_MAX__ - 1)
#endif
#ifndef INT_FAST32_MIN
#define INT_FAST32_MIN (-__INT_FAST32_MAX__ - 1)
#endif
#ifndef INT_FAST64_MIN
#define INT_FAST64_MIN (-__INT_FAST64_MAX__ - 1)
#endif
#ifndef UINT_FAST8_MAX
#define UINT_FAST8_MAX __UINT_FAST8_MAX__
#endif
#ifndef UINT_FAST16_MAX
#define UINT_FAST16_MAX __UINT_FAST16_MAX__
#endif
#ifndef UINT_FAST32_MAX
#define UINT_FAST32_MAX __UINT_FAST32_MAX__
#endif
#ifndef UINT_FAST64_MAX
#define UINT_FAST64_MAX __UINT_FAST64_MAX__
#endif

#ifndef INT8_MAX
#define INT8_MAX __INT8_MAX__
#endif
#ifndef INT16_MAX
#define INT16_MAX __INT16_MAX__
#endif
#ifndef INT32_MAX
#define INT32_MAX __INT32_MAX__
#endif
#ifndef INT64_MAX
#define INT64_MAX __INT64_MAX__
#endif
#ifndef INTPTR_MIN
#define INTPTR_MIN (-__INTPTR_MAX__ - 1)
#endif
#ifndef INTPTR_MAX
#define INTPTR_MAX __INTPTR_MAX__
#endif
#ifndef UINTPTR_MAX
#define UINTPTR_MAX __UINTPTR_MAX__
#endif
#ifndef INTMAX_MIN
#define INTMAX_MIN (-__INTMAX_MAX__ - 1)
#endif
#ifndef INTMAX_MAX
#define INTMAX_MAX __INTMAX_MAX__
#endif
#ifndef UINTMAX_MAX
#define UINTMAX_MAX __UINTMAX_MAX__
#endif
#ifndef PTRDIFF_MIN
#define PTRDIFF_MIN (-__PTRDIFF_MAX__ - 1)
#endif
#ifndef PTRDIFF_MAX
#define PTRDIFF_MAX __PTRDIFF_MAX__
#endif
#ifndef SIZE_MAX
#define SIZE_MAX __SIZE_MAX__
#endif
#ifndef SIG_ATOMIC_MIN
#define SIG_ATOMIC_MIN (-__SIG_ATOMIC_MAX__ - 1)
#endif
#ifndef SIG_ATOMIC_MAX
#define SIG_ATOMIC_MAX __SIG_ATOMIC_MAX__
#endif
#ifndef WCHAR_MIN
#define WCHAR_MIN __WCHAR_MIN__
#endif
#ifndef WCHAR_MAX
#define WCHAR_MAX __WCHAR_MAX__
#endif
#ifndef WINT_MIN
#define WINT_MIN __WINT_MIN__
#endif
#ifndef WINT_MAX
#define WINT_MAX __WINT_MAX__
#endif

#define INT8_C(c) __INT8_C(c)
#define INT16_C(c) __INT16_C(c)
#define INT32_C(c) __INT32_C(c)
#define INT64_C(c) __INT64_C(c)
#define UINT8_C(c) __UINT8_C(c)
#define UINT16_C(c) __UINT16_C(c)
#define UINT32_C(c) __UINT32_C(c)
#define UINT64_C(c) __UINT64_C(c)
#define INTMAX_C(c) __INTMAX_C(c)
#define UINTMAX_C(c) __UINTMAX_C(c)

#if defined(__STDC_WANT_IEC_60559_BFP_EXT__) \
    || (defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L)
#ifndef INT8_WIDTH
#define INT8_WIDTH 8
#endif
#ifndef UINT8_WIDTH
#define UINT8_WIDTH 8
#endif
#ifndef INT16_WIDTH
#define INT16_WIDTH 16
#endif
#ifndef UINT16_WIDTH
#define UINT16_WIDTH 16
#endif
#ifndef INT32_WIDTH
#define INT32_WIDTH 32
#endif
#ifndef UINT32_WIDTH
#define UINT32_WIDTH 32
#endif
#ifndef INT64_WIDTH
#define INT64_WIDTH 64
#endif
#ifndef UINT64_WIDTH
#define UINT64_WIDTH 64
#endif

#ifndef INT_LEAST8_WIDTH
#define INT_LEAST8_WIDTH __INT_LEAST8_WIDTH__
#endif
#ifndef UINT_LEAST8_WIDTH
#define UINT_LEAST8_WIDTH __INT_LEAST8_WIDTH__
#endif
#ifndef INT_LEAST16_WIDTH
#define INT_LEAST16_WIDTH __INT_LEAST16_WIDTH__
#endif
#ifndef UINT_LEAST16_WIDTH
#define UINT_LEAST16_WIDTH __INT_LEAST16_WIDTH__
#endif
#ifndef INT_LEAST32_WIDTH
#define INT_LEAST32_WIDTH __INT_LEAST32_WIDTH__
#endif
#ifndef UINT_LEAST32_WIDTH
#define UINT_LEAST32_WIDTH __INT_LEAST32_WIDTH__
#endif
#ifndef INT_LEAST64_WIDTH
#define INT_LEAST64_WIDTH __INT_LEAST64_WIDTH__
#endif
#ifndef UINT_LEAST64_WIDTH
#define UINT_LEAST64_WIDTH __INT_LEAST64_WIDTH__
#endif

#ifndef INT_FAST8_WIDTH
#define INT_FAST8_WIDTH __INT_FAST8_WIDTH__
#endif
#ifndef UINT_FAST8_WIDTH
#define UINT_FAST8_WIDTH __INT_FAST8_WIDTH__
#endif
#ifndef INT_FAST16_WIDTH
#define INT_FAST16_WIDTH __INT_FAST16_WIDTH__
#endif
#ifndef UINT_FAST16_WIDTH
#define UINT_FAST16_WIDTH __INT_FAST16_WIDTH__
#endif
#ifndef INT_FAST32_WIDTH
#define INT_FAST32_WIDTH __INT_FAST32_WIDTH__
#endif
#ifndef UINT_FAST32_WIDTH
#define UINT_FAST32_WIDTH __INT_FAST32_WIDTH__
#endif
#ifndef INT_FAST64_WIDTH
#define INT_FAST64_WIDTH __INT_FAST64_WIDTH__
#endif
#ifndef UINT_FAST64_WIDTH
#define UINT_FAST64_WIDTH __INT_FAST64_WIDTH__
#endif

#ifndef INTPTR_WIDTH
#define INTPTR_WIDTH __INTPTR_WIDTH__
#endif
#ifndef UINTPTR_WIDTH
#define UINTPTR_WIDTH __INTPTR_WIDTH__
#endif
#ifndef INTMAX_WIDTH
#define INTMAX_WIDTH __INTMAX_WIDTH__
#endif
#ifndef UINTMAX_WIDTH
#define UINTMAX_WIDTH __INTMAX_WIDTH__
#endif
#ifndef PTRDIFF_WIDTH
#define PTRDIFF_WIDTH __PTRDIFF_WIDTH__
#endif
#ifndef SIG_ATOMIC_WIDTH
#define SIG_ATOMIC_WIDTH __SIG_ATOMIC_WIDTH__
#endif
#ifndef SIZE_WIDTH
#define SIZE_WIDTH __SIZE_WIDTH__
#endif
#ifndef WCHAR_WIDTH
#define WCHAR_WIDTH __WCHAR_WIDTH__
#endif
#ifndef WINT_WIDTH
#define WINT_WIDTH __WINT_WIDTH__
#endif
#endif

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L
#ifndef __STDC_VERSION_STDINT_H__
#define __STDC_VERSION_STDINT_H__ 202311L
#endif
#endif

#endif
