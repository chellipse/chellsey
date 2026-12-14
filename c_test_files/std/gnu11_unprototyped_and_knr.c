// std: gnu11
// Mixing all the forms: calls through a bare `()` to a prototype defined
// later, a K&R definition after a `()` declaration, and a prototype (which
// then governs calls) declared against a K&R definition of `char`.
int early();
int later();
int mixed(int);
int pkr();
int pf(float);
int kr(a) unsigned char a; { return a; }
int pf(a) float a; { return (int)a; }
int mixed(a) char a; { return a + 1; }
int pkr(a) int a; { return a * 2; }
int main(void) {
    char c = 100;
    if (early(200, 1.5) != 201) return 1;
    if (kr(300) != 44) return 2;
    if (mixed(c) != 101) return 3;
    if (pkr(21) != 42) return 4;
    if (later(c) != 101) return 5;
    {
        float x = 3.0f;
        if (pf(x) != 3) return 6;
    }
    return 0;
}
int early(int a, double b) { return a + (int)b; }
int later(int x) { return x + 1; }
