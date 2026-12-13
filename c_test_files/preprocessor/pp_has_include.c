/* N3220 6.10.2: `__has_include` evaluates to 1 if the header can be found by
   `#include` search and 0 otherwise, supports both `"..."` and `<...>` forms
   and macro-expanded operands, and tests as defined under `defined`/`#ifdef`. */

#if !defined(__has_include)
#error __has_include must be defined
#endif
#ifndef __has_include
#error __has_include must satisfy #ifdef
#endif

#define Q_EXIST "pp_include_twice.h"
#define Q_NESTED "nested/include.h"
#define Q_MISS "no_such_header_xyz_12345.h"
#define A_NULL </dev/null>
#define HAS_INC(x) __has_include(x)

int main(void) {
    int ok = 0;

#if __has_include("pp_has_include.c")
    ok += 1;
#endif
#if __has_include("pp_include_twice.h")
    ok += 2;
#endif
#if __has_include("nested/include.h")
    ok += 4;
#endif
#if __has_include(</dev/null>)
    ok += 8;
#endif
#if __has_include(Q_EXIST) && __has_include(Q_NESTED) && __has_include(A_NULL) && HAS_INC("pp_include_twice.h")
    ok += 16;
#endif
#if !__has_include("no_such_header_xyz_12345.h") && !__has_include(<no_such_header_xyz_12345.h>) && !__has_include(Q_MISS)
    ok += 32;
#endif
#if !__has_include("nested")
    ok += 64;
#endif
#if 0
    ok += 128;
#elif __has_include("pp_has_include.c")
    ok += 128;
#endif

    return ok == 255 ? 0 : 1;
}
