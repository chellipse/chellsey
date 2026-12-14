/* A large string literal initializing a static char array: a million
   per-character stores must fold quickly and byte-exactly — regression test
   for the sparse static-image folding being linear in the number of stores
   (a whole-image rescan per store made an object this size time out). The
   literal is built by nesting a repeat macro: each level repeats the string
   literal ten times, giving 10^5 copies of "0123456789" (10^6 characters). */
#define R10(s) s s s s s s s s s s
#define R100000(s) R10(R10(R10(R10(R10(s)))))

static const char msg[] = R100000("0123456789");

int main(void) {
    long n = (long)(sizeof msg / sizeof msg[0]) - 1; /* minus the NUL */
    if (n != 1000000L) return 1;
    long sum = 0;
    for (long i = 0; i < n; i++) {
        if (msg[i] != (char)('0' + (int)(i % 10))) return 2;
        sum += msg[i];
    }
    /* each digit 0..9 occurs 100000 times; '0'..'9' sum to 525 per block */
    if (sum != 100000L * 525L) return 3;
    if (msg[n] != '\0') return 4;
    return 0;
}
