/* `__LINE__` expands from its own token location, including inside multi-line
   function-like macro arguments and backslash-newline spliced `#if`/`#elif`
   directives (N3220 6.10.10.2p1). */
#define ADD(a, b) ((a) + (b))
#define ID(x) x
#define L __LINE__

#if 1 && \
    __LINE__ == 9
int from_spliced_if(void) { return 1; }
#else
int from_spliced_if(void) { return 0; }
#endif

#if 0
#elif 1 && \
    __LINE__ == 17
int from_spliced_elif(void) { return 2; }
#else
int from_spliced_elif(void) { return 0; }
#endif

int main(void) {
    int a = ADD(
        __LINE__,
        __LINE__
    );
    int b = ADD(
        L,
        ID(
            __LINE__
        )
    );
#line 100
    int c = ADD(
        __LINE__,
        __LINE__
    );
    return (a + b + c + from_spliced_if() + from_spliced_elif()) & 255;
}
