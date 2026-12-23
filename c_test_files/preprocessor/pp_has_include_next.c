/* GNU `__has_include_next`: like `__has_include` but resuming the search
   after the directory the current file was found in, as `#include_next`
   does. In the main file (found by no search) it searches from the start.
   The two-directory chain is covered by the Rust unit test, which can
   pass `-I` directories. */

#if !defined(__has_include_next)
#error __has_include_next must be defined
#endif
#ifndef __has_include_next
#error __has_include_next must satisfy #ifdef
#endif

int main(void) {
    int ok = 0;

#if __has_include_next(</dev/null>)
    ok += 1;
#endif
#if !__has_include_next(<no_such_header_xyz_12345.h>) \
    && !__has_include_next("no_such_header_xyz_12345.h")
    ok += 2;
#endif
#if 0
    ok += 4;
#elif __has_include_next(</dev/null>)
    ok += 4;
#endif

    return ok == 7 ? 0 : 1;
}
