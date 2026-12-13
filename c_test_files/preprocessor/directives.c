#
#pragma unknown tokens are ignored
#warning example warning 42
#define NUMBER 100
#line NUMBER "presumed.c"
#define X 1
#if 0
#elifndef X
#error wrong
#elifdef X
#define RESULT 42
#else
#error wrong
#endif
#if 1
#elifdef malformed ignored tokens
#elifndef
#else
#endif
%:
int main(void) { return RESULT; }
