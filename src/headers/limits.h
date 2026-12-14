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

#endif
