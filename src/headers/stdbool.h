/* <stdbool.h>: before C23, bool/true/false are macros over _Bool; in C23
   they are keywords and only the feature macro remains. */
#ifndef _CHELLSEY_STDBOOL_H
#define _CHELLSEY_STDBOOL_H

#if defined(__STDC_VERSION__) && __STDC_VERSION__ > 202202L
#define __bool_true_false_are_defined 1
#else
#ifndef bool
#define bool _Bool
#endif
#ifndef true
#define true ((bool)1)
#endif
#ifndef false
#define false ((bool)0)
#endif
#define __bool_true_false_are_defined 1
#endif

#endif
