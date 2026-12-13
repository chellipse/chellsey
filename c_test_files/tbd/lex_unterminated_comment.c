// error: unterminated comment
int main(void) {
    int x = 4;
    int *p = &x;
    return 8 /*p;
}
// ---
// error: unterminated comment
int main(void) { return 0; } /* unterminated
