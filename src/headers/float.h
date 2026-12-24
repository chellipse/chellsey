/* <float.h>: characteristics of the floating types, spelled through the
   predefined __FLT_*, __DBL_* and __LDBL_* macros of the target. */
#ifndef _CHELLSEY_FLOAT_H
#define _CHELLSEY_FLOAT_H

#ifndef FLT_RADIX
#define FLT_RADIX __FLT_RADIX__
#endif
#ifndef FLT_ROUNDS
#define FLT_ROUNDS 1
#endif
#ifndef FLT_EVAL_METHOD
#ifdef __STDC_WANT_IEC_60559_TYPES_EXT__
#define FLT_EVAL_METHOD __FLT_EVAL_METHOD_TS_18661_3__
#else
#define FLT_EVAL_METHOD __FLT_EVAL_METHOD__
#endif
#endif

#ifndef FLT_MAX
#define FLT_MAX __FLT_MAX__
#endif
#ifndef FLT_MIN
#define FLT_MIN __FLT_MIN__
#endif
#ifndef FLT_EPSILON
#define FLT_EPSILON __FLT_EPSILON__
#endif
#ifndef FLT_MANT_DIG
#define FLT_MANT_DIG __FLT_MANT_DIG__
#endif
#ifndef FLT_MAX_EXP
#define FLT_MAX_EXP __FLT_MAX_EXP__
#endif
#ifndef FLT_MIN_EXP
#define FLT_MIN_EXP __FLT_MIN_EXP__
#endif
#ifndef FLT_MAX_10_EXP
#define FLT_MAX_10_EXP __FLT_MAX_10_EXP__
#endif
#ifndef FLT_MIN_10_EXP
#define FLT_MIN_10_EXP __FLT_MIN_10_EXP__
#endif
#ifndef FLT_DIG
#define FLT_DIG __FLT_DIG__
#endif
#ifndef FLT_DECIMAL_DIG
#define FLT_DECIMAL_DIG __FLT_DECIMAL_DIG__
#endif
#ifndef FLT_DENORM_MIN
#define FLT_DENORM_MIN __FLT_DENORM_MIN__
#endif
#ifndef FLT_TRUE_MIN
#define FLT_TRUE_MIN __FLT_DENORM_MIN__
#endif
#ifndef FLT_NORM_MAX
#define FLT_NORM_MAX __FLT_NORM_MAX__
#endif
#ifndef FLT_HAS_DENORM
#define FLT_HAS_DENORM __FLT_HAS_DENORM__
#endif
#ifndef FLT_HAS_SUBNORM
#define FLT_HAS_SUBNORM __FLT_HAS_DENORM__
#endif
#ifndef FLT_HAS_INFINITY
#define FLT_HAS_INFINITY __FLT_HAS_INFINITY__
#endif
#ifndef FLT_HAS_QUIET_NAN
#define FLT_HAS_QUIET_NAN __FLT_HAS_QUIET_NAN__
#endif
#ifndef FLT_IS_IEC_60559
#define FLT_IS_IEC_60559 __FLT_IS_IEC_60559__
#endif

#ifndef DBL_MAX
#define DBL_MAX __DBL_MAX__
#endif
#ifndef DBL_MIN
#define DBL_MIN __DBL_MIN__
#endif
#ifndef DBL_EPSILON
#define DBL_EPSILON __DBL_EPSILON__
#endif
#ifndef DBL_MANT_DIG
#define DBL_MANT_DIG __DBL_MANT_DIG__
#endif
#ifndef DBL_MAX_EXP
#define DBL_MAX_EXP __DBL_MAX_EXP__
#endif
#ifndef DBL_MIN_EXP
#define DBL_MIN_EXP __DBL_MIN_EXP__
#endif
#ifndef DBL_MAX_10_EXP
#define DBL_MAX_10_EXP __DBL_MAX_10_EXP__
#endif
#ifndef DBL_MIN_10_EXP
#define DBL_MIN_10_EXP __DBL_MIN_10_EXP__
#endif
#ifndef DBL_DIG
#define DBL_DIG __DBL_DIG__
#endif
#ifndef DBL_DECIMAL_DIG
#define DBL_DECIMAL_DIG __DBL_DECIMAL_DIG__
#endif
#ifndef DBL_DENORM_MIN
#define DBL_DENORM_MIN __DBL_DENORM_MIN__
#endif
#ifndef DBL_TRUE_MIN
#define DBL_TRUE_MIN __DBL_DENORM_MIN__
#endif
#ifndef DBL_NORM_MAX
#define DBL_NORM_MAX __DBL_NORM_MAX__
#endif
#ifndef DBL_HAS_DENORM
#define DBL_HAS_DENORM __DBL_HAS_DENORM__
#endif
#ifndef DBL_HAS_SUBNORM
#define DBL_HAS_SUBNORM __DBL_HAS_DENORM__
#endif
#ifndef DBL_HAS_INFINITY
#define DBL_HAS_INFINITY __DBL_HAS_INFINITY__
#endif
#ifndef DBL_HAS_QUIET_NAN
#define DBL_HAS_QUIET_NAN __DBL_HAS_QUIET_NAN__
#endif
#ifndef DBL_IS_IEC_60559
#define DBL_IS_IEC_60559 __DBL_IS_IEC_60559__
#endif

#ifndef LDBL_MAX
#define LDBL_MAX __LDBL_MAX__
#endif
#ifndef LDBL_MIN
#define LDBL_MIN __LDBL_MIN__
#endif
#ifndef LDBL_EPSILON
#define LDBL_EPSILON __LDBL_EPSILON__
#endif
#ifndef LDBL_MANT_DIG
#define LDBL_MANT_DIG __LDBL_MANT_DIG__
#endif
#ifndef LDBL_MAX_EXP
#define LDBL_MAX_EXP __LDBL_MAX_EXP__
#endif
#ifndef LDBL_MIN_EXP
#define LDBL_MIN_EXP __LDBL_MIN_EXP__
#endif
#ifndef LDBL_MAX_10_EXP
#define LDBL_MAX_10_EXP __LDBL_MAX_10_EXP__
#endif
#ifndef LDBL_MIN_10_EXP
#define LDBL_MIN_10_EXP __LDBL_MIN_10_EXP__
#endif
#ifndef LDBL_DIG
#define LDBL_DIG __LDBL_DIG__
#endif
#ifndef LDBL_DECIMAL_DIG
#define LDBL_DECIMAL_DIG __LDBL_DECIMAL_DIG__
#endif
#ifndef LDBL_DENORM_MIN
#define LDBL_DENORM_MIN __LDBL_DENORM_MIN__
#endif
#ifndef LDBL_TRUE_MIN
#define LDBL_TRUE_MIN __LDBL_DENORM_MIN__
#endif
#ifndef LDBL_NORM_MAX
#define LDBL_NORM_MAX __LDBL_NORM_MAX__
#endif
#ifndef LDBL_HAS_DENORM
#define LDBL_HAS_DENORM __LDBL_HAS_DENORM__
#endif
#ifndef LDBL_HAS_SUBNORM
#define LDBL_HAS_SUBNORM __LDBL_HAS_DENORM__
#endif
#ifndef LDBL_HAS_INFINITY
#define LDBL_HAS_INFINITY __LDBL_HAS_INFINITY__
#endif
#ifndef LDBL_HAS_QUIET_NAN
#define LDBL_HAS_QUIET_NAN __LDBL_HAS_QUIET_NAN__
#endif
#ifndef LDBL_IS_IEC_60559
#define LDBL_IS_IEC_60559 __LDBL_IS_IEC_60559__
#endif

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L
#if __FLT_HAS_INFINITY__
#ifndef INFINITY
#define INFINITY (__builtin_inff())
#endif
#endif
#if __FLT_HAS_QUIET_NAN__
#ifndef NAN
#define NAN (__builtin_nanf(""))
#endif
#ifndef FLT_SNAN
#define FLT_SNAN (__builtin_nansf(""))
#endif
#endif
#if __DBL_HAS_QUIET_NAN__
#ifndef DBL_SNAN
#define DBL_SNAN (__builtin_nans(""))
#endif
#endif
#if __LDBL_HAS_QUIET_NAN__
#ifndef LDBL_SNAN
#define LDBL_SNAN (__builtin_nansl(""))
#endif
#endif
#ifndef __STDC_VERSION_FLOAT_H__
#define __STDC_VERSION_FLOAT_H__ 202311L
#endif
#endif

#ifdef __STDC_WANT_IEC_60559_TYPES_EXT__

#ifndef FLT32_MAX
#define FLT32_MAX __FLT32_MAX__
#endif
#ifndef FLT32_MIN
#define FLT32_MIN __FLT32_MIN__
#endif
#ifndef FLT32_EPSILON
#define FLT32_EPSILON __FLT32_EPSILON__
#endif
#ifndef FLT32_MANT_DIG
#define FLT32_MANT_DIG __FLT32_MANT_DIG__
#endif
#ifndef FLT32_MAX_EXP
#define FLT32_MAX_EXP __FLT32_MAX_EXP__
#endif
#ifndef FLT32_MIN_EXP
#define FLT32_MIN_EXP __FLT32_MIN_EXP__
#endif
#ifndef FLT32_MAX_10_EXP
#define FLT32_MAX_10_EXP __FLT32_MAX_10_EXP__
#endif
#ifndef FLT32_MIN_10_EXP
#define FLT32_MIN_10_EXP __FLT32_MIN_10_EXP__
#endif
#ifndef FLT32_DIG
#define FLT32_DIG __FLT32_DIG__
#endif
#ifndef FLT32_DECIMAL_DIG
#define FLT32_DECIMAL_DIG __FLT32_DECIMAL_DIG__
#endif
#ifndef FLT32_DENORM_MIN
#define FLT32_DENORM_MIN __FLT32_DENORM_MIN__
#endif
#ifndef FLT32_TRUE_MIN
#define FLT32_TRUE_MIN __FLT32_DENORM_MIN__
#endif
#ifndef FLT32_NORM_MAX
#define FLT32_NORM_MAX __FLT32_NORM_MAX__
#endif
#ifndef FLT32_HAS_DENORM
#define FLT32_HAS_DENORM __FLT32_HAS_DENORM__
#endif
#ifndef FLT32_HAS_SUBNORM
#define FLT32_HAS_SUBNORM __FLT32_HAS_DENORM__
#endif
#ifndef FLT32_HAS_INFINITY
#define FLT32_HAS_INFINITY __FLT32_HAS_INFINITY__
#endif
#ifndef FLT32_HAS_QUIET_NAN
#define FLT32_HAS_QUIET_NAN __FLT32_HAS_QUIET_NAN__
#endif
#ifndef FLT32_IS_IEC_60559
#define FLT32_IS_IEC_60559 __FLT32_IS_IEC_60559__
#endif

#ifndef FLT64_MAX
#define FLT64_MAX __FLT64_MAX__
#endif
#ifndef FLT64_MIN
#define FLT64_MIN __FLT64_MIN__
#endif
#ifndef FLT64_EPSILON
#define FLT64_EPSILON __FLT64_EPSILON__
#endif
#ifndef FLT64_MANT_DIG
#define FLT64_MANT_DIG __FLT64_MANT_DIG__
#endif
#ifndef FLT64_MAX_EXP
#define FLT64_MAX_EXP __FLT64_MAX_EXP__
#endif
#ifndef FLT64_MIN_EXP
#define FLT64_MIN_EXP __FLT64_MIN_EXP__
#endif
#ifndef FLT64_MAX_10_EXP
#define FLT64_MAX_10_EXP __FLT64_MAX_10_EXP__
#endif
#ifndef FLT64_MIN_10_EXP
#define FLT64_MIN_10_EXP __FLT64_MIN_10_EXP__
#endif
#ifndef FLT64_DIG
#define FLT64_DIG __FLT64_DIG__
#endif
#ifndef FLT64_DECIMAL_DIG
#define FLT64_DECIMAL_DIG __FLT64_DECIMAL_DIG__
#endif
#ifndef FLT64_DENORM_MIN
#define FLT64_DENORM_MIN __FLT64_DENORM_MIN__
#endif
#ifndef FLT64_TRUE_MIN
#define FLT64_TRUE_MIN __FLT64_DENORM_MIN__
#endif
#ifndef FLT64_NORM_MAX
#define FLT64_NORM_MAX __FLT64_NORM_MAX__
#endif
#ifndef FLT64_HAS_DENORM
#define FLT64_HAS_DENORM __FLT64_HAS_DENORM__
#endif
#ifndef FLT64_HAS_SUBNORM
#define FLT64_HAS_SUBNORM __FLT64_HAS_DENORM__
#endif
#ifndef FLT64_HAS_INFINITY
#define FLT64_HAS_INFINITY __FLT64_HAS_INFINITY__
#endif
#ifndef FLT64_HAS_QUIET_NAN
#define FLT64_HAS_QUIET_NAN __FLT64_HAS_QUIET_NAN__
#endif
#ifndef FLT64_IS_IEC_60559
#define FLT64_IS_IEC_60559 __FLT64_IS_IEC_60559__
#endif

#ifndef FLT32X_MAX
#define FLT32X_MAX __FLT32X_MAX__
#endif
#ifndef FLT32X_MIN
#define FLT32X_MIN __FLT32X_MIN__
#endif
#ifndef FLT32X_EPSILON
#define FLT32X_EPSILON __FLT32X_EPSILON__
#endif
#ifndef FLT32X_MANT_DIG
#define FLT32X_MANT_DIG __FLT32X_MANT_DIG__
#endif
#ifndef FLT32X_MAX_EXP
#define FLT32X_MAX_EXP __FLT32X_MAX_EXP__
#endif
#ifndef FLT32X_MIN_EXP
#define FLT32X_MIN_EXP __FLT32X_MIN_EXP__
#endif
#ifndef FLT32X_MAX_10_EXP
#define FLT32X_MAX_10_EXP __FLT32X_MAX_10_EXP__
#endif
#ifndef FLT32X_MIN_10_EXP
#define FLT32X_MIN_10_EXP __FLT32X_MIN_10_EXP__
#endif
#ifndef FLT32X_DIG
#define FLT32X_DIG __FLT32X_DIG__
#endif
#ifndef FLT32X_DECIMAL_DIG
#define FLT32X_DECIMAL_DIG __FLT32X_DECIMAL_DIG__
#endif
#ifndef FLT32X_DENORM_MIN
#define FLT32X_DENORM_MIN __FLT32X_DENORM_MIN__
#endif
#ifndef FLT32X_TRUE_MIN
#define FLT32X_TRUE_MIN __FLT32X_DENORM_MIN__
#endif
#ifndef FLT32X_NORM_MAX
#define FLT32X_NORM_MAX __FLT32X_NORM_MAX__
#endif
#ifndef FLT32X_HAS_DENORM
#define FLT32X_HAS_DENORM __FLT32X_HAS_DENORM__
#endif
#ifndef FLT32X_HAS_SUBNORM
#define FLT32X_HAS_SUBNORM __FLT32X_HAS_DENORM__
#endif
#ifndef FLT32X_HAS_INFINITY
#define FLT32X_HAS_INFINITY __FLT32X_HAS_INFINITY__
#endif
#ifndef FLT32X_HAS_QUIET_NAN
#define FLT32X_HAS_QUIET_NAN __FLT32X_HAS_QUIET_NAN__
#endif
#ifndef FLT32X_IS_IEC_60559
#define FLT32X_IS_IEC_60559 __FLT32X_IS_IEC_60559__
#endif

#ifndef FLT64X_MAX
#define FLT64X_MAX __FLT64X_MAX__
#endif
#ifndef FLT64X_MIN
#define FLT64X_MIN __FLT64X_MIN__
#endif
#ifndef FLT64X_EPSILON
#define FLT64X_EPSILON __FLT64X_EPSILON__
#endif
#ifndef FLT64X_MANT_DIG
#define FLT64X_MANT_DIG __FLT64X_MANT_DIG__
#endif
#ifndef FLT64X_MAX_EXP
#define FLT64X_MAX_EXP __FLT64X_MAX_EXP__
#endif
#ifndef FLT64X_MIN_EXP
#define FLT64X_MIN_EXP __FLT64X_MIN_EXP__
#endif
#ifndef FLT64X_MAX_10_EXP
#define FLT64X_MAX_10_EXP __FLT64X_MAX_10_EXP__
#endif
#ifndef FLT64X_MIN_10_EXP
#define FLT64X_MIN_10_EXP __FLT64X_MIN_10_EXP__
#endif
#ifndef FLT64X_DIG
#define FLT64X_DIG __FLT64X_DIG__
#endif
#ifndef FLT64X_DECIMAL_DIG
#define FLT64X_DECIMAL_DIG __FLT64X_DECIMAL_DIG__
#endif
#ifndef FLT64X_DENORM_MIN
#define FLT64X_DENORM_MIN __FLT64X_DENORM_MIN__
#endif
#ifndef FLT64X_TRUE_MIN
#define FLT64X_TRUE_MIN __FLT64X_DENORM_MIN__
#endif
#ifndef FLT64X_NORM_MAX
#define FLT64X_NORM_MAX __FLT64X_NORM_MAX__
#endif
#ifndef FLT64X_HAS_DENORM
#define FLT64X_HAS_DENORM __FLT64X_HAS_DENORM__
#endif
#ifndef FLT64X_HAS_SUBNORM
#define FLT64X_HAS_SUBNORM __FLT64X_HAS_DENORM__
#endif
#ifndef FLT64X_HAS_INFINITY
#define FLT64X_HAS_INFINITY __FLT64X_HAS_INFINITY__
#endif
#ifndef FLT64X_HAS_QUIET_NAN
#define FLT64X_HAS_QUIET_NAN __FLT64X_HAS_QUIET_NAN__
#endif
#ifndef FLT64X_IS_IEC_60559
#define FLT64X_IS_IEC_60559 __FLT64X_IS_IEC_60559__
#endif

#ifndef FLT128_MAX
#define FLT128_MAX __FLT128_MAX__
#endif
#ifndef FLT128_MIN
#define FLT128_MIN __FLT128_MIN__
#endif
#ifndef FLT128_EPSILON
#define FLT128_EPSILON __FLT128_EPSILON__
#endif
#ifndef FLT128_MANT_DIG
#define FLT128_MANT_DIG __FLT128_MANT_DIG__
#endif
#ifndef FLT128_MAX_EXP
#define FLT128_MAX_EXP __FLT128_MAX_EXP__
#endif
#ifndef FLT128_MIN_EXP
#define FLT128_MIN_EXP __FLT128_MIN_EXP__
#endif
#ifndef FLT128_MAX_10_EXP
#define FLT128_MAX_10_EXP __FLT128_MAX_10_EXP__
#endif
#ifndef FLT128_MIN_10_EXP
#define FLT128_MIN_10_EXP __FLT128_MIN_10_EXP__
#endif
#ifndef FLT128_DIG
#define FLT128_DIG __FLT128_DIG__
#endif
#ifndef FLT128_DECIMAL_DIG
#define FLT128_DECIMAL_DIG __FLT128_DECIMAL_DIG__
#endif
#ifndef FLT128_DENORM_MIN
#define FLT128_DENORM_MIN __FLT128_DENORM_MIN__
#endif
#ifndef FLT128_TRUE_MIN
#define FLT128_TRUE_MIN __FLT128_DENORM_MIN__
#endif
#ifndef FLT128_NORM_MAX
#define FLT128_NORM_MAX __FLT128_NORM_MAX__
#endif
#ifndef FLT128_HAS_DENORM
#define FLT128_HAS_DENORM __FLT128_HAS_DENORM__
#endif
#ifndef FLT128_HAS_SUBNORM
#define FLT128_HAS_SUBNORM __FLT128_HAS_DENORM__
#endif
#ifndef FLT128_HAS_INFINITY
#define FLT128_HAS_INFINITY __FLT128_HAS_INFINITY__
#endif
#ifndef FLT128_HAS_QUIET_NAN
#define FLT128_HAS_QUIET_NAN __FLT128_HAS_QUIET_NAN__
#endif
#ifndef FLT128_IS_IEC_60559
#define FLT128_IS_IEC_60559 __FLT128_IS_IEC_60559__
#endif

#ifndef FLT16_MAX
#define FLT16_MAX __FLT16_MAX__
#endif
#ifndef FLT16_MIN
#define FLT16_MIN __FLT16_MIN__
#endif
#ifndef FLT16_EPSILON
#define FLT16_EPSILON __FLT16_EPSILON__
#endif
#ifndef FLT16_MANT_DIG
#define FLT16_MANT_DIG __FLT16_MANT_DIG__
#endif
#ifndef FLT16_MAX_EXP
#define FLT16_MAX_EXP __FLT16_MAX_EXP__
#endif
#ifndef FLT16_MIN_EXP
#define FLT16_MIN_EXP __FLT16_MIN_EXP__
#endif
#ifndef FLT16_MAX_10_EXP
#define FLT16_MAX_10_EXP __FLT16_MAX_10_EXP__
#endif
#ifndef FLT16_MIN_10_EXP
#define FLT16_MIN_10_EXP __FLT16_MIN_10_EXP__
#endif
#ifndef FLT16_DIG
#define FLT16_DIG __FLT16_DIG__
#endif
#ifndef FLT16_DECIMAL_DIG
#define FLT16_DECIMAL_DIG __FLT16_DECIMAL_DIG__
#endif
#ifndef FLT16_DENORM_MIN
#define FLT16_DENORM_MIN __FLT16_DENORM_MIN__
#endif
#ifndef FLT16_TRUE_MIN
#define FLT16_TRUE_MIN __FLT16_DENORM_MIN__
#endif
#ifndef FLT16_NORM_MAX
#define FLT16_NORM_MAX __FLT16_NORM_MAX__
#endif
#ifndef FLT16_HAS_DENORM
#define FLT16_HAS_DENORM __FLT16_HAS_DENORM__
#endif
#ifndef FLT16_HAS_SUBNORM
#define FLT16_HAS_SUBNORM __FLT16_HAS_DENORM__
#endif
#ifndef FLT16_HAS_INFINITY
#define FLT16_HAS_INFINITY __FLT16_HAS_INFINITY__
#endif
#ifndef FLT16_HAS_QUIET_NAN
#define FLT16_HAS_QUIET_NAN __FLT16_HAS_QUIET_NAN__
#endif
#ifndef FLT16_IS_IEC_60559
#define FLT16_IS_IEC_60559 __FLT16_IS_IEC_60559__
#endif

#endif /* __STDC_WANT_IEC_60559_TYPES_EXT__ */

#ifndef DECIMAL_DIG
#define DECIMAL_DIG __DECIMAL_DIG__
#endif

#endif
