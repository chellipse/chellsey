// error: expected macro name after `#define`
#define
int main(void) { return 0; }
// ---
// error: macro name must be an identifier
#define 123 456
int main(void) { return 0; }
// ---
// error: expected macro name after `#undef`
#undef
int main(void) { return 0; }
// ---
// error: directive
#include
int main(void) { return 0; }
// ---
// error: boom
#error boom
int main(void) { return 0; }
// ---
// error: directive
#bogus
int main(void) { return 0; }
// ---
// error: directive
#123
int main(void) { return 0; }
// ---
// error: line number
#line 0
int main(void) { return 0; }
// ---
// error: line number
#line 2147483648
int main(void) { return 0; }
// ---
// error: file string
#line 10 42
int main(void) { return 0; }
// ---
// error: extra tokens
#line 10 "a" 42
int main(void) { return 0; }
// ---
// error: extra tokens
#include "a" "b"
int main(void) { return 0; }
// ---
// error: without
#elifdef X
int main(void) { return 0; }
// ---
// error: after
#if 1
#else
#elifndef X
#endif
int main(void) { return 0; }
// ---
// error: identifier
#if 0
#elifdef X Y
#endif
int main(void) { return 0; }
// ---
// error: include nesting exceeds 200
#include "c_test_files/preprocessor/recursive.h"
int main(void) { return 0; }
// ---
// error: repeated inclusion diagnostic
#include "c_test_files/preprocessor/second_include_error.h"
#include "c_test_files/preprocessor/second_include_error.h"
// ---
// error: negative embed limit
#embed "c_test_files/preprocessor/byte.bin" limit(-1)
// ---
// error: duplicate embed parameter
#embed "c_test_files/preprocessor/byte.bin" limit(1) limit(1)
// ---
// error: unsupported embed parameter
#embed "c_test_files/preprocessor/byte.bin" bogus(1)
// ---
// error: defined
int main(void) { return
#embed "c_test_files/preprocessor/byte.bin" limit(defined X)
; }
// ---
// error: predefined macro
#define __FILE__ "fake.c"
int main(void) { return 0; }
// ---
// error: predefined macro
#define __DATE__ "Jan  1 2000"
int main(void) { return 0; }
// ---
// error: predefined macro
#define __TIME__ "00:00:00"
int main(void) { return 0; }
// ---
// error: predefined macro
#define __STDC__ 1
int main(void) { return 0; }
// ---
// error: unbalanced embed parameter
#embed "/dev/null" if_empty(a[0%>)
int main(void) { return 0; }
// ---
// error: unbalanced embed parameter
#embed "/dev/null" if_empty(<% 1 :>)
int main(void) { return 0; }
// ---
// error: cannot be used as a macro name
#define __has_include 1
int main(void) { return 0; }
// ---
// error: cannot be used as a macro name
#define __has_embed 1
int main(void) { return 0; }
// ---
// error: cannot be used as a macro name
#define __has_c_attribute 1
int main(void) { return 0; }
// ---
// error: header name
#if __has_include()
#endif
int main(void) { return 0; }
// ---
// error: extra tokens
#if __has_include("c_test_files/preprocessor/pp_include_twice.h" extra)
#endif
int main(void) { return 0; }
// ---
// error: header name
#if __has_embed()
#endif
int main(void) { return 0; }
// ---
// error: negative embed limit
#if __has_embed("c_test_files/preprocessor/byte.bin" limit(-1))
#endif
int main(void) { return 0; }
// ---
// error: duplicate embed parameter
#if __has_embed("c_test_files/preprocessor/byte.bin" limit(1) limit(1))
#endif
int main(void) { return 0; }
// ---
// error: defined
#if __has_embed("c_test_files/preprocessor/byte.bin" limit(defined X))
#endif
int main(void) { return 0; }
// ---
// error: attribute token
#if __has_c_attribute()
#endif
int main(void) { return 0; }
// ---
// error: attribute token
#if __has_c_attribute(123)
#endif
int main(void) { return 0; }
// ---
// error: attribute token
#if __has_c_attribute(a b)
#endif
int main(void) { return 0; }
// ---
// error: ends unexpectedly
#if (
#endif
int main(void) { return 0; }
// ---
// error: header name
#include <
int main(void) { return 0; }
// ---
// error: unterminated embed parameter
#embed "c_test_files/preprocessor/byte.bin" limit(
int main(void) { return 0; }
// ---
// error: line number
#line
int main(void) { return 0; }
// ---
// error: no expression
#if 0
#elif
#endif
int main(void) { return 0; }
// ---
// error: unterminated
#if __has_include(
#endif
int main(void) { return 0; }
// ---
// error: unterminated
#if __has_embed(
#endif
int main(void) { return 0; }
// ---
// error: unterminated
#if __has_c_attribute(
#endif
int main(void) { return 0; }
// ---
// error: cannot include
#include "no_such_file_xyz_12345.h"
int main(void) { return 0; }
// ---
// error: cannot include
#include "c_test_files"
int main(void) { return 0; }
// ---
// error: cannot read embed resource
#embed "no_such_file_xyz_12345.bin"
int main(void) { return 0; }
// ---
// error: cannot read embed resource
#embed "c_test_files"
int main(void) { return 0; }
// ---
// error: invalid `#pragma push_macro` directive
#pragma push_macro X
int main(void) { return 0; }
// ---
// error: invalid `#pragma pop_macro` directive
#pragma pop_macro("X"
int main(void) { return 0; }
// ---
// error: invalid `#pragma push_macro` directive
#define NAME "X"
#pragma push_macro(NAME)
int main(void) { return 0; }
// ---
// error: invalid `#pragma pop_macro` directive
_Pragma("pop_macro(X)")
int main(void) { return 0; }
// ---
// error: `_Pragma` takes a parenthesized string literal
_Pragma(1)
int main(void) { return 0; }
// ---
// error: `_Pragma` takes a parenthesized string literal
int x = 1 _Pragma;
int main(void) { return 0; }
// ---
// tbd: a directive within a `_Pragma` operand
_Pragma("chellsey_unknown"
#define Y
)
int main(void) { return 0; }
// ---
// error: `_Pragma` cannot be used as a macro name
#define _Pragma(x)
int main(void) { return 0; }
// ---
// error: cannot be used as a macro name
#define __has_attribute 1
int main(void) { return 0; }
// ---
// error: cannot be used as a macro name
#undef __has_attribute
int main(void) { return 0; }
// ---
// error: attribute token
#if __has_attribute()
#endif
int main(void) { return 0; }
// ---
// error: attribute token
#if __has_attribute(123)
#endif
int main(void) { return 0; }
// ---
// error: attribute token
#if __has_attribute(a b)
#endif
int main(void) { return 0; }
// ---
// error: cannot be used as a macro name
#define __has_builtin 1
int main(void) { return 0; }
// ---
// error: requires an identifier
#if __has_builtin()
#endif
int main(void) { return 0; }
// ---
// error: requires an identifier
#if __has_builtin(123)
#endif
int main(void) { return 0; }
// ---
// error: expected `)` after
#if __has_builtin(a b)
#endif
int main(void) { return 0; }
// ---
// error: cannot be used as a macro name
#define __has_include_next 1
int main(void) { return 0; }
// ---
// error: header name
#if __has_include_next()
#endif
int main(void) { return 0; }
// ---
// error: extra tokens
#if __has_include_next("a.h" extra)
#endif
int main(void) { return 0; }
