// std: c23
// C23 removed trigraphs, so (like gcc) they are not replaced here.
int printf(const char *, ...);
int strcmp(const char *, const char *);

int main(void) {
    char *s = "??<x??> ??/ ??=";
    printf("%s\n", s);
    return strcmp(s, "??<x??> ??/ ??=");
}
