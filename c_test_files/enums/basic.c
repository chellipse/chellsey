enum E { A, B = 5, C, };
enum F { X = -1, Y };
enum G { A2=1 * 2 + 3, B2 = A2 << 2, C2 = (int)sizeof(int), D2 = !0 };
int main(void) {
    if (A != 0 || B != 5 || C != 6) return 1;
    if (X != -1 || Y != 0) return 2;
    if (A2 != 7 || B2 != 28 || C2 != 4 || D2 != 0) return 3;
    if (sizeof(enum E) != 4 || sizeof(enum F) != 4) return 4;
    if (sizeof(A) != 4 || sizeof(X) != 4) return 5;
    enum E e = C;
    e = A;
    if (e != 0) return 6;
    e++;
    if (e != 1) return 7;
    return 0;
}
