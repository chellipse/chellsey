/* A moderately large object with an all-zero braced initializer is
   zero-filled storage like a tentative definition: compiling it must
   not materialize a full byte image of the object. Every element reads
   back zero, and the far end scribbled on stays scribbled. */
static int big[16 * 1024 * 1024] = {0};

int main(void) {
    long total = 0;
    for (long i = 0; i < (long)(sizeof big / sizeof big[0]); i++)
        total += big[i];
    if (total != 0) return 1;
    big[0] = 3;
    big[8 * 1024 * 1024] = 4;
    big[16 * 1024 * 1024 - 1] = 5;
    if (big[0] + big[8 * 1024 * 1024] + big[16 * 1024 * 1024 - 1] != 12)
        return 2;
    if (big[12345] != 0 || big[16 * 1024 * 1024 - 2] != 0) return 3;
    return 0;
}
