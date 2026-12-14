/* Automatic character arrays initialized from string literals (N3220
   6.7.10p14): successive bytes, the null terminator only if there is room,
   the rest zero; an unknown bound takes the literal's size; the literal may
   be braced, may be one row of a two-dimensional array, and may initialize
   a character-array member of a structure (with or without braces around
   the structure's other members). Each initialization runs every time its
   declaration is reached. */
int puts(const char *s);

struct named {
    int id;
    char tag[6];
    unsigned char raw[3];
};

int sum(const char *s, int n) {
    int t = 0;
    for (int i = 0; i < n; i++)
        t += s[i];
    return t;
}

int fill(int round) {
    char buf[8] = "ab";
    int was = buf[5];
    buf[5] = 'z';
    return was + round;
}

int main(void) {
    char exact[3] = "abc";
    char sized[3] = "ab";
    char padded[6] = "hi";
    char whole[] = "hello";
    char braced[] = {"braced"};
    const char kept[4] = {"x"};
    signed char high[] = "\xff";
    unsigned char uhigh[] = "\xff";
    char rows[2][4] = {"one", "two"};
    char rows_braced[][3] = {{"ab"}, "cd", {'e', 'f'}};
    struct named n = {7, "label", "ok"};
    struct named m = {.tag = "t", .id = 2};
    struct named arr[2] = {{1, "a", ""}, 2, "bb", "z"};
    puts(whole);
    puts(braced);
    puts(rows[1]);
    puts(n.tag);
    if (sizeof whole != 6 || sizeof braced != 7 || sizeof rows_braced != 6)
        return 1;
    if (sum(exact, 3) != 'a' + 'b' + 'c' || sized[2] != 0 || padded[5] != 0 || kept[1] != 0)
        return 2;
    if (high[0] != -1 || uhigh[0] != 255 || rows_braced[2][1] != 'f' || rows_braced[1][0] != 'c')
        return 3;
    if (n.raw[1] != 'k' || n.raw[2] != 0 || m.tag[0] != 't' || m.tag[1] != 0 || m.id != 2)
        return 4;
    if (arr[1].id != 2 || arr[1].tag[1] != 'b' || arr[1].raw[0] != 'z' || arr[0].raw[0] != 0)
        return 5;
    if (fill(0) != 0 || fill(1) != 1)
        return 6;
    return 0;
}
