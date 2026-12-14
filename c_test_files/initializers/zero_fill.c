/* Elements without an initializer are zero (N3220 6.7.10p22), for small and
   large arrays of every element width and odd total sizes, every time the
   declaration is reached — including over a stack full of garbage and on
   each iteration of a loop. */
int scribble(int v) {
    long junk[300];
    for (int i = 0; i < 300; i++)
        junk[i] = v * 1000003L + i;
    return (int)junk[v & 255];
}

int bytes(int k) {
    unsigned char c[67] = {[3] = 3, [66] = 66};
    int bad = 0;
    for (int i = 0; i < 67; i++)
        if (c[i] != (i == 3 || i == 66 ? i : 0))
            bad++;
    c[k] = 9;
    return bad;
}

int shorts(int k) {
    short s[37] = {1};
    int bad = s[0] != 1;
    for (int i = 1; i < 37; i++)
        bad += s[i] != 0;
    s[k] = 9;
    return bad;
}

int longs(int k) {
    long l[1000] = {[999] = -1};
    int bad = l[999] != -1;
    for (int i = 0; i < 999; i++)
        bad += l[i] != 0;
    l[k] = 9;
    return bad;
}

int small(int k) {
    char t[3] = {};
    int u[5] = {k};
    return t[0] + t[1] + t[2] + u[1] + u[2] + u[3] + u[4] + (u[0] != k);
}

int main(void) {
    int bad = 0;
    for (int round = 0; round < 3; round++) {
        scribble(round + 1);
        bad += bytes(round) + shorts(round) + longs(round) + small(round + 5);
        // a loop-scoped array is fresh on each pass
        int fresh[20] = {round};
        bad += fresh[0] != round;
        for (int i = 1; i < 20; i++)
            bad += fresh[i] != 0;
        fresh[19] = 1234;
    }
    return bad;
}
