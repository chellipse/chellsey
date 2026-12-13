#if !defined(__STDC__) || !defined(__STDC_VERSION__) || !defined(__STDC_HOSTED__) || !defined(__LINE__)
#error missing predefined macros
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
