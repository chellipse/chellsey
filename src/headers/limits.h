/* <limits.h>: implementation limits of the basic integer types, spelled
   through the target's predefined __*_MAX__ macros. Self-contained: unlike
   gcc's, this copy never chains to a system limits.h, so it behaves the
   same freestanding. */
#ifndef _CHELLSEY_LIMITS_H
#define _CHELLSEY_LIMITS_H

#ifndef CHAR_BIT
#define CHAR_BIT __CHAR_BIT__
#endif
#ifndef SCHAR_MIN
#define SCHAR_MIN (-__SCHAR_MAX__ - 1)
#endif
#ifndef SCHAR_MAX
#define SCHAR_MAX __SCHAR_MAX__
#endif
#ifndef UCHAR_MAX
#define UCHAR_MAX (2 * __SCHAR_MAX__ + 1)
#endif
#ifndef CHAR_MIN
#define CHAR_MIN (-__SCHAR_MAX__ - 1)
#endif
#ifndef CHAR_MAX
#define CHAR_MAX __SCHAR_MAX__
#endif
#ifndef SHRT_MIN
#define SHRT_MIN (-__SHRT_MAX__ - 1)
#endif
#ifndef SHRT_MAX
#define SHRT_MAX __SHRT_MAX__
#endif
#ifndef USHRT_MAX
#define USHRT_MAX (2 * __SHRT_MAX__ + 1)
#endif
#ifndef INT_MIN
#define INT_MIN (-__INT_MAX__ - 1)
#endif
#ifndef INT_MAX
#define INT_MAX __INT_MAX__
#endif
#ifndef UINT_MAX
#define UINT_MAX (2U * __INT_MAX__ + 1U)
#endif
#ifndef LONG_MIN
#define LONG_MIN (-__LONG_MAX__ - 1)
#endif
#ifndef LONG_MAX
#define LONG_MAX __LONG_MAX__
#endif
#ifndef ULONG_MAX
#define ULONG_MAX (2UL * __LONG_MAX__ + 1UL)
#endif
#ifndef LLONG_MIN
#define LLONG_MIN (-__LONG_LONG_MAX__ - 1)
#endif
#ifndef LLONG_MAX
#define LLONG_MAX __LONG_LONG_MAX__
#endif
#ifndef ULLONG_MAX
#define ULLONG_MAX (2ULL * __LONG_LONG_MAX__ + 1ULL)
#endif

#ifndef MB_LEN_MAX
#define MB_LEN_MAX 16
#endif
#ifndef WORD_BIT
#define WORD_BIT 32
#endif
#ifndef LONG_BIT
#define LONG_BIT 64
#endif

#if defined(__STDC_WANT_IEC_60559_BFP_EXT__) \
    || (defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L)
#ifndef CHAR_WIDTH
#define CHAR_WIDTH __SCHAR_WIDTH__
#endif
#ifndef SCHAR_WIDTH
#define SCHAR_WIDTH __SCHAR_WIDTH__
#endif
#ifndef UCHAR_WIDTH
#define UCHAR_WIDTH __SCHAR_WIDTH__
#endif
#ifndef SHRT_WIDTH
#define SHRT_WIDTH __SHRT_WIDTH__
#endif
#ifndef USHRT_WIDTH
#define USHRT_WIDTH __SHRT_WIDTH__
#endif
#ifndef INT_WIDTH
#define INT_WIDTH __INT_WIDTH__
#endif
#ifndef UINT_WIDTH
#define UINT_WIDTH __INT_WIDTH__
#endif
#ifndef LONG_WIDTH
#define LONG_WIDTH __LONG_WIDTH__
#endif
#ifndef ULONG_WIDTH
#define ULONG_WIDTH __LONG_WIDTH__
#endif
#ifndef LLONG_WIDTH
#define LLONG_WIDTH __LONG_LONG_WIDTH__
#endif
#ifndef ULLONG_WIDTH
#define ULLONG_WIDTH __LONG_LONG_WIDTH__
#endif
#endif

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L
#ifndef BOOL_MAX
#define BOOL_MAX 1
#endif
#ifndef BOOL_WIDTH
#define BOOL_WIDTH 1
#endif
/* BITINT_MAXWIDTH stays undefined until _BitInt(N) is implemented. */
#ifdef __BITINT_MAXWIDTH__
#ifndef BITINT_MAXWIDTH
#define BITINT_MAXWIDTH __BITINT_MAXWIDTH__
#endif
#endif
#ifndef __STDC_VERSION_LIMITS_H__
#define __STDC_VERSION_LIMITS_H__ 202311L
#endif
#endif

#endif
