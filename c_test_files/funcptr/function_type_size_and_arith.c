// std: gnu17
// GNU treats a function type as size and alignment 1 (like `void`) and
// steps function pointers by one byte.

void f(void) {}
int g(int);

int main(void) {
    if (sizeof f != 1) return 1;
    if (sizeof(f) != 1) return 2;
    if (sizeof(int(void)) != 1) return 3;
    if (_Alignof(f) != 1) return 4;
    if (_Alignof(int(int)) != 1) return 5;
    if (sizeof(void (*)(void)) != sizeof f + 7) return 6;

    void (*p)(void) = f;
    p++;
    p--;
    if (p != f) return 7;
    if ((p + 3) - p != 3) return 8;
    if ((f + 2) - f != 2) return 9;
    return 0;
}
