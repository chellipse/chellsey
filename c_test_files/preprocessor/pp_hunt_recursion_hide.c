/* Recursion blocking (hide sets): self- and mutually-referential
   macros terminate; a macro name produced by rescan is not re-expanded
   even when the following tokens come from the file; and a
   function-like name completed by a `(` that a macro expands to. */
int SELF(int x) { return x + 100; }
int M(int x) { return x + 7; }
int N(int x) { return x + 70; }

#define LP (
#define RP )
#define EMPTY
#define INC(x) ((x) + 1)
#define ID(x) x
#define SELF(x) SELF(x)
#define M(a) N(a)
#define N(a) M(a)

int main(void) {
    int r = 0;
    r += ID(INC LP 4 RP);  /* 5 */
    r += ID(INC)(40);      /* 41 */
    r += INC(EMPTY 1);     /* 2 */
    r += SELF(1) & 255;    /* painted blue: calls the real SELF(1) */
    r += M(1) & 255;       /* mutually recursive: terminates as a call */
    return r & 255;
}
