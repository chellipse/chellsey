// std: gnu23
// Old-style (K&R) definitions in GNU23: gcc accepts the form with a warning
// (C23 removed it from the grammar but forbids nothing), `()` in a
// declaration still means `(void)`, and a K&R definition standing alone
// provides no prototype, so calls through it are unchecked promoted
// variadic calls. A prototype composes with a K&R definition as before C23.
int solo(a) int a; { return a + 1; }
int chr(a) char a; { return (unsigned char)a; }
int flo(a) float a; { return (int)(a * 2); }
int few(a, b) int a; int b; { (void)b; return a; }
int pint(int);
int pint(a) char a; { return a + 1; }
int pchr(char);
int pchr(a) char a; { return (unsigned char)a; }
int pdbl(double);
int pdbl(a) float a; { return (int)a; }
int vpf(int, ...);
int vpf(a) int a; { return a + 1; }
int after(a) char a; { return a + 1; }
int after(int);
int main(void) {
    if (solo(41) != 42) return 1;
    if (solo(41, 999) != 42) return 2;
    if (chr(300) != 44) return 3;
    if (flo(2.5) != 5) return 4;
    if (few(42) != 42) return 5;
    if (pint(41) != 42) return 6;
    if (pchr(300) != 44) return 7;
    if (pdbl(41.0) != 41) return 8;
    if (vpf(41, 99) != 42) return 9;
    if (after(41) != 42) return 10;
    return 0;
}
