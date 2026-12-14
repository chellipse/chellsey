// GNU asm labels rename the symbol a declaration links under (the
// mechanism behind glibc's __REDIRECT declarations): the declared name
// stays callable, the definition goes by the label.
extern int f(void) __asm__("g");
extern int x __asm__("y");

int g(void) {
    return 5;
}
int y = 3;

int main(void) {
    if (f() != 5) return 1;
    if (x != 3) return 2;
    return 0;
}
