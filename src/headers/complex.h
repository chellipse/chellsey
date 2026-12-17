/* <complex.h>: the system header, plus C11's CMPLX macros (7.3.9.3),
   which the system header provides only to newer compilers than the GNU C
   4.2.1 chellsey claims to be. __builtin_complex forms the value from
   its two parts whatever their signs, so CMPLX(0.0, INFINITY) keeps its
   real part zero. */
#include_next <complex.h>

#if defined __USE_ISOC11 && !defined CMPLX
#define CMPLX(x, y) __builtin_complex((double)(x), (double)(y))
#define CMPLXF(x, y) __builtin_complex((float)(x), (float)(y))
#define CMPLXL(x, y) __builtin_complex((long double)(x), (long double)(y))
#endif
