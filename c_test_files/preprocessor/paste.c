/* Token pasting (6.10.5.3): identifiers, numbers, punctuators, object-like
   pasting, placemarkers, __VA_OPT__ interaction, rescanning, and digraph %:%:. */
#define EMPTY
#define OBJ_NAME obj ## _val
#define CAT(a, b) a ## b
#define XCAT(a, b) CAT(a, b)
#define CAT3(a, b, c) a ## b ## c
#define DCAT(a, b) a %:%: b
#define OPT_CAT(a, ...) a ## __VA_OPT__(_ ## __VA_ARGS__)
#define NUM_A 1
#define NUM_B 2
#define AB 7

int main(void) {
    int OBJ_NAME = 5;
    int v1 = 3;
    int v2 = 4;
    int v_2 = 6;
    int r = 0;

    /* identifier & object-like pasting */
    r = r + OBJ_NAME + CAT(v, 1) + DCAT(v, 2);

    /* unexpanded vs prescanned pasting */
    int NUM_A_val = 2;
    r = r + CAT(NUM_A, _val);
    r = r + XCAT(NUM_A, NUM_B);

    /* pasted macro name rescans */
    r = r + CAT(A, B);

    /* number & punctuator pasting */
    int n = CAT(1, 0);
    n CAT(+, =) CAT(0x, 4);
    n = n CAT(<, <) 1;
    r = r + n;

    /* placemarkers with empty arguments */
    r = r + CAT(, 3) + CAT(4, ) + CAT3(1, , 2) + CAT3(, 5, ) + CAT(, ) 0;

    /* __VA_OPT__ + ## */
    int opt = 1;
    int opt_2 = 9;
    r = r + OPT_CAT(opt) + OPT_CAT(opt, ) + OPT_CAT(opt, EMPTY) + OPT_CAT(opt, 2);

    /* multi-token paste operands: only boundary tokens paste */
    r = r + CAT(1 + v, 1 + 2);

    return r;
}
