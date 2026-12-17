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
#define FLT_EVAL_METHOD __FLT_EVAL_METHOD__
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

#ifndef DECIMAL_DIG
#define DECIMAL_DIG __DECIMAL_DIG__
#endif

#endif
