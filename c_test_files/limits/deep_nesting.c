/* Deep nesting, built by object-like macros that expand to runs of opening and
   closing tokens: 10,000 parentheses around an expression, 10,000
   parenthesized pointer declarators, and 1,000-deep unary, block, `if`, and
   conditional chains. Each compiles without exhausting the compiler's stack.
   Returns 0. */

#define OPEN1 ( ( ( ( ( ( ( ( ( (
#define OPEN2 OPEN1 OPEN1 OPEN1 OPEN1 OPEN1 OPEN1 OPEN1 OPEN1 OPEN1 OPEN1
#define OPEN3 OPEN2 OPEN2 OPEN2 OPEN2 OPEN2 OPEN2 OPEN2 OPEN2 OPEN2 OPEN2
#define OPEN4 OPEN3 OPEN3 OPEN3 OPEN3 OPEN3 OPEN3 OPEN3 OPEN3 OPEN3 OPEN3

#define CLOSE1 ) ) ) ) ) ) ) ) ) )
#define CLOSE2 CLOSE1 CLOSE1 CLOSE1 CLOSE1 CLOSE1 CLOSE1 CLOSE1 CLOSE1 CLOSE1 CLOSE1
#define CLOSE3 CLOSE2 CLOSE2 CLOSE2 CLOSE2 CLOSE2 CLOSE2 CLOSE2 CLOSE2 CLOSE2 CLOSE2
#define CLOSE4 CLOSE3 CLOSE3 CLOSE3 CLOSE3 CLOSE3 CLOSE3 CLOSE3 CLOSE3 CLOSE3 CLOSE3

#define STARS1 (* (* (* (* (* (* (* (* (* (*
#define STARS2 STARS1 STARS1 STARS1 STARS1 STARS1 STARS1 STARS1 STARS1 STARS1 STARS1
#define STARS3 STARS2 STARS2 STARS2 STARS2 STARS2 STARS2 STARS2 STARS2 STARS2 STARS2
#define STARS4 STARS3 STARS3 STARS3 STARS3 STARS3 STARS3 STARS3 STARS3 STARS3 STARS3

#define NEG1 - ( - ( - ( - ( - ( - ( - ( - ( - ( - (
#define NEG2 NEG1 NEG1 NEG1 NEG1 NEG1 NEG1 NEG1 NEG1 NEG1 NEG1
#define NEG3 NEG2 NEG2 NEG2 NEG2 NEG2 NEG2 NEG2 NEG2 NEG2 NEG2

#define LBRACE1 { { { { { { { { { {
#define LBRACE2 LBRACE1 LBRACE1 LBRACE1 LBRACE1 LBRACE1 LBRACE1 LBRACE1 LBRACE1 LBRACE1 LBRACE1
#define LBRACE3 LBRACE2 LBRACE2 LBRACE2 LBRACE2 LBRACE2 LBRACE2 LBRACE2 LBRACE2 LBRACE2 LBRACE2

#define RBRACE1 } } } } } } } } } }
#define RBRACE2 RBRACE1 RBRACE1 RBRACE1 RBRACE1 RBRACE1 RBRACE1 RBRACE1 RBRACE1 RBRACE1 RBRACE1
#define RBRACE3 RBRACE2 RBRACE2 RBRACE2 RBRACE2 RBRACE2 RBRACE2 RBRACE2 RBRACE2 RBRACE2 RBRACE2

#define IF1 if (x == 42) if (x == 42) if (x == 42) if (x == 42) if (x == 42) \
            if (x == 42) if (x == 42) if (x == 42) if (x == 42) if (x == 42)
#define IF2 IF1 IF1 IF1 IF1 IF1 IF1 IF1 IF1 IF1 IF1
#define IF3 IF2 IF2 IF2 IF2 IF2 IF2 IF2 IF2 IF2 IF2

#define COND1 0 ? 1 :0 ? 2 : 0 ? 3 : 0 ? 4 : 0 ? 5 : 0 ? 6 : 0 ? 7 : 0 ? 8 : 0 ? 9 : 0 ? 10 :
#define COND2 COND1 COND1 COND1 COND1 COND1 COND1 COND1 COND1 COND1 COND1
#define COND3 COND2 COND2 COND2 COND2 COND2 COND2 COND2 COND2 COND2 COND2

int main(void) {
    int x = OPEN4 41 CLOSE4 + 1;
    if (x != 42) return 1;

    int STARS4 p CLOSE4 = 0;
    if (p != 0) return 2;

    /* an even number of negations */
    if (NEG3 x CLOSE3 != 42) return 3;

    int hits = 0;
    LBRACE3 hits++; RBRACE3
    if (hits != 1) return 4;

    IF3 hits++;
    if (hits != 2) return 5;

    /* every `0 ?` takes its last arm, nesting right down to the 7 */
    if ((COND3 7) != 7) return 6;

    return 0;
}
