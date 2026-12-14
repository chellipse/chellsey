// std: c23
// Fixed underlying types (6.7.2.2): the enumeration type is that type,
// so sizes, conversions, and promotions follow it.
enum A : int { A1 = 5, A2, A3 = 7L, A4 };
enum B : unsigned char { B1 = 200, B2 };
enum C : long { C1 = 5, C2 = 6U };
enum D : unsigned int { D1 = 5, D2 };
// An incomplete fixed enumeration already has its size.
enum F : unsigned char;
int main(void) {
    if (sizeof(A1) != 4 || sizeof(A3) != 4 || sizeof(enum A) != 4) return 1;
    if (A2 != 6 || A4 != 8) return 2;
    if (sizeof(B1) != 1 || sizeof(enum B) != 1 || B2 != 201) return 3;
    if (sizeof(C1) != 8 || sizeof(C2) != 8 || sizeof(enum C) != 8) return 4;
    if (sizeof(D1) != 4 || sizeof(enum D) != 4) return 5;
    // Converting an out-of-range value wraps to the underlying type.
    enum B b = B1;
    b = 300;
    if (b != 44) return 6;
    // In arithmetic the enumerator promotes from its underlying type.
    if (B1 + 100 != 300) return 7;
    enum A a = A3;
    if (a != 7) return 8;
    enum : unsigned char { E1 = 65 } anon;
    if (sizeof(anon) != 1) return 9;
    anon = E1 + 1;
    if (anon != 66) return 10;
    enum F f = 65;
    if (sizeof(f) != 1 || f != 65) return 11;
    return 0;
}
