/* Misc macro features: identical redefinition (6.10.5p2), #undef + redef,
   self-referential hide sets, variadic edge cases, and stringizing through
   pasting/discard paths (without string literals in expressions). */
#define A 10
#define A   10
#define ADD(x, y) ((x) + (y))
#define ADD( x , y )   ((x) + (y))

#define B 1
#undef B
#undef NEVER_DEFINED
#define B 2

#define HASH #
#define DROP(x) 1
#define EXPAND_THEN_DROP(x) DROP(x)
#define STR(x) #x
#define DSTR(x) %:x
#define VSTR(...) #__VA_ARGS__
#define OSTR(a, ...) #__VA_OPT__(a + __VA_ARGS__)
#define WIDE(s) L ## #s

#define COMMA_OPT(...) (0 __VA_OPT__(+ 5))
#define SPACED_OPT(...) (0 __VA_OPT__ (+ 3))
#define NESTED_PARENS(a, ...) (0 __VA_OPT__(+ ((a) + (__VA_ARGS__))))
#define EMPTY_OPT(...) (1 __VA_OPT__())
#define ID(x) x
#define INC(x) ((x) + 1)
#define LP (
#define OPEN INC(

int main(void) {
    /* self-referential macro must terminate via hide sets */
    int self = 4;
    #define self (self + 1)
    int s = self;
    #undef self

    /* stringizing expanded via prescan into DROP (verifies #, %:, L ## #s,
       #__VA_ARGS__, #__VA_OPT__, and escaping of char constants without
       requiring string-literal expression codegen) */
    int d = EXPAND_THEN_DROP(STR(a + b))
          + EXPAND_THEN_DROP(DSTR('\n'))
          + EXPAND_THEN_DROP(VSTR(1, 2, 3))
          + EXPAND_THEN_DROP(OSTR(1, 2))
          + EXPAND_THEN_DROP(OSTR(1))
          + EXPAND_THEN_DROP(WIDE(hi))
          + DROP(HASH)
          + DROP(OPEN 41);

    /* F(,) has a comma token in __VA_ARGS__, so __VA_OPT__ IS active */
    int v = COMMA_OPT(,) + SPACED_OPT(1) + NESTED_PARENS(2, 3) + EMPTY_OPT(1);

    /* bare function-like macro name completed by enclosing tokens (6.10.5.1) */
    int c = ID(INC)(4) + ID(INC LP 5));

    return A + ADD(B, s) + d + v + c;
}
