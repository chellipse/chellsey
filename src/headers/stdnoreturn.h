/* <stdnoreturn.h>: before C23, noreturn is a macro over _Noreturn. */
#ifndef _CHELLSEY_STDNORETURN_H
#define _CHELLSEY_STDNORETURN_H

#if !(defined(__STDC_VERSION__) && __STDC_VERSION__ > 202202L)
#ifndef noreturn
#define noreturn _Noreturn
#endif
#endif
#ifndef __noreturn_defined
#define __noreturn_defined 1
#endif

#endif
