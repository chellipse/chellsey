typedef enum { A = 1 } E;
typedef enum F { B = 2 } F;
typedef enum F *FP;
typedef enum : unsigned char { C = 66 } G;
struct S { E e; F f; G g; };
int main(void) {
    E x = A;
    F y = B;
    enum F z = B;
    if (x != z) return 1;
    FP p = &y;
    if (*p != 2) return 2;
    if (sizeof(G) != 1) return 3;
    struct S s = { A, B, C };
    if (s.e != 1 || s.f != 2 || s.g != 66) return 4;
    const E cx = A;
    if (cx != 1) return 5;
    return 0;
}
