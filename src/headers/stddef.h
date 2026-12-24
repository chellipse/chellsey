/* <stddef.h>: common macro and type definitions, built on the target's
   predefined __*_TYPE__ macros. Partial inclusions (a lone __need_* macro,
   as glibc's internal headers do) still see every definition, which is
   harmless: the names all denote the same types. */
#ifndef _CHELLSEY_STDDEF_H
#define _CHELLSEY_STDDEF_H

typedef __SIZE_TYPE__ size_t;
typedef __PTRDIFF_TYPE__ ptrdiff_t;
typedef __WCHAR_TYPE__ wchar_t;
/* wint_t is not part of the public <stddef.h> definitions (gcc and
   clang provide it only to a partial inclusion asking for it, the
   __need_wint_t mechanism glibc's internal headers use) */
#if defined(__need_wint_t)
typedef __WINT_TYPE__ wint_t;
#endif

#ifndef NULL
#define NULL ((void *)0)
#endif

#define offsetof(type, member) __builtin_offsetof(type, member)

typedef struct {
    long double __ld;
    long long __ll;
} max_align_t;

#if defined(__STDC_VERSION__) && __STDC_VERSION__ > 202202L
typedef __builtin_nullptr_t nullptr_t;
#define unreachable() __builtin_unreachable()
#ifndef __STDC_VERSION_STDDEF_H__
#define __STDC_VERSION_STDDEF_H__ 202311L
#endif
#endif

#undef __need_size_t
#undef __need_ptrdiff_t
#undef __need_wchar_t
#undef __need_wint_t
#undef __need_max_align_t
#undef __need_NULL
#undef __need_offsetof
#undef __need_nullptr_t

#endif
