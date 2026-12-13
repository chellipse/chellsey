#if !defined(__STDC__) || !defined(__STDC_VERSION__) || !defined(__STDC_HOSTED__) \
    || !defined(__LINE__) || !defined(__FILE__) || !defined(__DATE__) || !defined(__TIME__)
#error missing predefined macros
#endif
#ifndef __FILE__
#error __FILE__ not defined
#endif
#ifndef __DATE__
#error __DATE__ not defined
#endif
#ifndef __TIME__
#error __TIME__ not defined
#endif
#if __STDC__ != 1 || __STDC_VERSION__ != 202311L
#error wrong predefined values
#endif
#define LINE __LINE__
int main(void) {
    int x = __LINE__;
    int y = LINE;
    return y - x;
}
