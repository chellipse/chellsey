enum E { A = 20, B = 1 };
enum E twice(enum E e) { return e + e; }
enum E call_it(enum E (*fp)(enum E), enum E v) { return fp(v); }
int main(void) {
    enum E (*fp)(enum E) = twice;
    if (fp(A) != 40) return 1;
    if ((*fp)(A) != 40) return 2;
    enum E (*gp)(enum E) = &twice;
    if (gp(B) != 2) return 3;
    if (call_it(twice, A) != 40) return 4;
    enum E (*hp)(enum E) = fp;
    if (hp(A) != 40) return 5;
    return 0;
}
