/* `extern` on a block-scope function declaration (N3220 6.7.2, 6.2.2p5):
   it denotes the same external-linkage entity as a plain block-scope
   declaration, including one defined later in the translation unit. */
int f(void) { return 1; }
int g(int x) { return x * 2; }

int main(void) {
    extern int f(void);
    extern int g(int);
    extern int h(void);
    return f() + g(9) + h(); /* 1 + 18 + 3 = 22 */
}

int h(void) { return 3; }
