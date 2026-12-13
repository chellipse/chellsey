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
