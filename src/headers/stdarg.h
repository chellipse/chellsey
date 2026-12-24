/* <stdarg.h>: variable arguments, over the compiler's va builtins.
   `va_list` is the predeclared SysV tag array. */
#ifndef _CHELLSEY_STDARG_H
#define _CHELLSEY_STDARG_H

typedef __builtin_va_list va_list;
/* the alias glibc's own headers spell the type by */
typedef __builtin_va_list __gnuc_va_list;

#if defined(__STDC_VERSION__) && __STDC_VERSION__ > 202202L
/* C23: va_start takes just the va_list */
#define va_start(ap, ...) __builtin_c23_va_start(ap)
#ifndef __STDC_VERSION_STDARG_H__
#define __STDC_VERSION_STDARG_H__ 202311L
#endif
#else
#define va_start(ap, last) __builtin_va_start(ap, last)
#endif
#define va_arg(ap, type) __builtin_va_arg(ap, type)
#define va_end(ap) __builtin_va_end(ap)
#define va_copy(dest, src) __builtin_va_copy(dest, src)

#endif
