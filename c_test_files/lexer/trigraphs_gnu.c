// std: gnu17
// Trigraphs are not replaced in GNU modes (gcc requires -trigraphs
// there), so these sequences stay literal text.
int printf(const char *, ...);
int strcmp(const char *, const char *);

int main(void) {
    char *s = "??<x??> ??/ ??=";
    int t = 1 ? 2 : 3;
    printf("%s %d %c %c\n", s, t, '?', s[8]);
    return strcmp(s, "??<x??> ??/ ??=") + (t != 2);
}
