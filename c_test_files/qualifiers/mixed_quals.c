/* Qualifiers in any position and repeated: specifiers (`int const`,
   `const const int`) and after each `*` in a declarator chain. */
int main(void) {
    int x = 1;
    const const int a = 3;
    int const b = 4;
    int *const *volatile pp = 0;
    int *p = &x;
    pp = &p;
    return x + a + b + **pp;
}
