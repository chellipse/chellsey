/* <stdalign.h>: before C23, alignas/alignof are macros over the
   underscored keywords; the feature macro is defined in every mode. */
#ifndef _CHELLSEY_STDALIGN_H
#define _CHELLSEY_STDALIGN_H

#if !(defined(__STDC_VERSION__) && __STDC_VERSION__ > 202202L)
#ifndef alignas
#define alignas _Alignas
#endif
#ifndef alignof
#define alignof _Alignof
#endif
#endif
#ifndef __alignof_defined
#define __alignof_defined 1
#endif
#ifndef __alignas_defined
#define __alignas_defined 1
#endif

#endif
