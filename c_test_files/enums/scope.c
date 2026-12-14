enum E { A = 1, B = A + 10 };
int main(void) {
    int A = 7;
    if (A != 7) return 1;
    {
        // The enumerator shadows the variable in this block.
        enum F { A = 9 };
        if (A != 9) return 2;
        // A new tag in this scope shadows the file-scope tag.
        enum E { C = 3 };
        enum E e = C;
        if (e != 3 || sizeof(e) != 4) return 3;
    }
    if (A != 7) return 4;
    if (B != 11) return 5;
    // The file-scope tag is in view again past the block.
    enum E x = B;
    if (x != 11) return 6;
    {
        int B = 2;
        if (B != 2) return 7;
    }
    if (B != 11) return 8;
    int i = 0;
    for (enum G { N = 3 }; i < N; i++) {
        if (i != N - 3) return 9;
    }
    if (i != 3) return 10;
    return 0;
}
