/* Plain string literals (N3220 6.4.5): a static `char[N]` with a null
   terminator, decaying to `char *`; escapes decode, adjacent literals
   concatenate (p5), `sizeof` sees the whole array, and `&"..."` points to
   it. Literals may initialize static pointers and static `char` arrays. */
int puts(const char *s);
int putchar(int c);
unsigned long strlen(const char *s);

const char *greeting = "hello, " "world";
char *table[3];
static char buf[] = "abc";
char exact[3] = "xyz";
char padded[6] = "hi";
const unsigned char bytes[] = "\x01\377";

int count(const char *s, char c) {
    int n = 0;
    for (; *s; s++)
        n += *s == c;
    return n;
}

int main(void) {
    puts(greeting);
    puts("tab:\there, quote:\" backslash:\\ octal:\101\102");
    const char *p = "line" "\n" "two";
    while (*p)
        putchar(*p++);
    putchar('\n');
    static const char *names = "static local";
    puts(names);
    char (*whole)[4] = &"abc";
    table[1] = "one";
    buf[0] = 'X';
    puts(buf);
    if (sizeof "abc" != 4 || sizeof "" != 1 || (*whole)[2] != 'c')
        return 1;
    if (strlen(greeting) != 12 || strlen("") != 0 || "xyz"[1] != 'y' || *table[1] != 'o')
        return 2;
    if (sizeof buf != 4 || sizeof exact != 3 || exact[2] != 'z' || padded[5] != 0)
        return 3;
    if (sizeof bytes != 3 || bytes[1] != 255 || "\0x"[1] != 'x')
        return 4;
    return count("banana", 'a') + count("é", 'x'); /* 3 */
}
