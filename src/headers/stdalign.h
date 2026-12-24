/* <stdalign.h>: before C23, alignas/alignof are macros over the
   underscored keywords and the feature macros are defined; C23 (7.15)
   empties the header because alignas/alignof are keywords. */
#ifndef _CHELLSEY_STDALIGN_H
#define _CHELLSEY_STDALIGN_H

#if !(defined(__STDC_VERSION__) && __STDC_VERSION__ > 202202L)
#ifndef alignas
#define alignas _Alignas
#endif
#ifndef alignof
#define alignof _Alignof
#endif
#ifndef __alignas_is_defined
#define __alignas_is_defined 1
#endif
#ifndef __alignof_is_defined
#define __alignof_is_defined 1
#endif
#endif

#endif
