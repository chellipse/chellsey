/* Stringification whitespace normalisation (observable through the
   filename handed to #embed) and token pasting forming identifiers,
   numbers and operators, including placemarkers for empty arguments. */
#define S(x) #x
#define XS(x) S(x)
#define CAT(a, b) a##b
#define CAT3(a, b, c) a##b##c
#define DROP(x) 42

int main(void) {
    int r = 0;
    int a =
#embed XS(   /dev/null   ) if_empty(11)
    ;
    int b =
#embed XS(/dev/\
null) if_empty(22)
    ;
    int v1 = 3;
    int n = CAT(1, 0);
    n CAT(+, =) CAT(0x, 4);
    r += a + b;
    r += CAT(v, 1);
    r += n;
    r += CAT(, 5) + CAT(6, ) + CAT3(1, , 2);
    r += DROP(S('\n'));
    r += DROP(S('\\'));
    return r & 255;
}
