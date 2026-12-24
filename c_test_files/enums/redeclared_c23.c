// flags: -std=c23
// Identical content may redeclare an enumeration from C23 on (6.7.2.2);
// the values agree even though the second spelling computes them.
enum E { A = 1 + 2, B };
enum E { A = 3, B = 4 };
enum E { B = 4, A = 3 };
enum F : unsigned char { X = 65, Y = 1, Z = 2 };
enum F : unsigned char { Y = 1, Z, X = 65 };
int main(void) {
    if (A != 3 || B != 4) return 1;
    enum E e = B;
    if (e != 4) return 2;
    if (sizeof(enum F) != 1 || X != 65 || Y != 1 || Z != 2) return 3;
    return 0;
}
