/* <complex.h>: chellsey implements no _Complex types yet
   (__STDC_NO_COMPLEX__ is predefined in every mode), so the header is
   cleanly unavailable instead of failing deep inside the system
   copy's declarations. Code that guards its use with
   __STDC_NO_COMPLEX__ never reaches this file. */
#ifndef _CHELLSEY_COMPLEX_H
#define _CHELLSEY_COMPLEX_H

#error "<complex.h> is unavailable: chellsey does not yet support _Complex (__STDC_NO_COMPLEX__)"

#endif /* _CHELLSEY_COMPLEX_H */
