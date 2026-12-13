/* N3220 6.10.2: `__has_c_attribute` evaluates to the implementation's support
   year-month for a supported attribute token (202311L for N3220 6.7.13
   standard attributes) or 0 when unsupported, accepts `ident` and
   `ident :: ident` forms with macro expansion, and tests as defined under
   `defined`/`#ifdef`. */

#if !defined(__has_c_attribute)
#error __has_c_attribute must be defined
#endif
#ifndef __has_c_attribute
#error __has_c_attribute must satisfy #ifdef
#endif

#define STD_OK(a) (__has_c_attribute(a) == 0 || __has_c_attribute(a) == 202311L)
#define ATTR_NAME nodiscard
#define HAS_ATTR(x) __has_c_attribute(x)

int main(void) {
    int ok = 0;

#if STD_OK(deprecated) && STD_OK(__deprecated__)
    ok += 1;
#endif
#if STD_OK(fallthrough) && STD_OK(__fallthrough__)
    ok += 2;
#endif
#if STD_OK(maybe_unused) && STD_OK(__maybe_unused__)
    ok += 4;
#endif
#if STD_OK(nodiscard) && STD_OK(__nodiscard__) && STD_OK(ATTR_NAME)
    ok += 8;
#endif
#if STD_OK(noreturn) && STD_OK(__noreturn__)
    ok += 16;
#endif
#if STD_OK(unsequenced) && STD_OK(__unsequenced__) && STD_OK(reproducible) && STD_OK(__reproducible__)
    ok += 32;
#endif
#if __has_c_attribute(no_such_attr_xyz) == 0 && __has_c_attribute(vendor::no_such_attr) == 0 && HAS_ATTR(no_such_attr_xyz) == 0
    ok += 64;
#endif
#if 0
    ok += 128;
#elif __has_c_attribute(no_such_attr_xyz) == 0
    ok += 128;
#endif

    return ok == 255 ? 0 : 1;
}
