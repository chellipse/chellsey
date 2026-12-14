// Attributes on the enumeration specifier and on enumerators are accepted
// (and, having no code generation effect here, ignored).
enum [[deprecated]] E { A [[deprecated]] = 1, B };
__attribute__((deprecated)) enum F { C = 3 };
int main(void) {
    enum E e = B;
    if (e != 2 || A != 1) return 1;
    enum F f = C;
    if (f != 3) return 2;
    return 0;
}
