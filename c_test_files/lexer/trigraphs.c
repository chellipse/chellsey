// std: c17
// 5.2.1.1: trigraphs are replaced in phase 1 in strict C11/C17, so the
// brackets, braces, operators, and characters below all come from
// trigraph spellings, including inside literals; `??/` at end of line
// becomes a backslash that splices the next line (phase 2).
int printf(const char *, ...);
int strcmp(const char *, const char *);

??=define TEN 10

int main(void) ??<
    int a??(2??) = ??<1, 2??>;
    int b = ??- -TEN;
    int c = 3??/
+ 4;
    char *s = "??<x??> ????=";
    printf("%d %d %d %d %c %d %c %c %s\n", a??(0??), a??(1??), b, c,
           '??'', '??'' == '?', "??!??-"[0], "??!??-"[1], s);
    return a??(0??) - 1 + (b != 9) + (c != 7) + ('??'' != '^')
           + strcmp(s, "{x} ??#");
??>
