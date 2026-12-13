/* __LINE__ inside arguments of a multi-line function-like macro invocation
   expands to the macro name's line instead of the line of __LINE__ (also affects
   backslash-newline spliced #if/#elif; N3220 6.10.10.2p1). gcc returns 17;
   chellsey returns 14. */
#define ADD(a, b) ((a) + (b))
int main(void) {
    return ADD(
        __LINE__,
        __LINE__
    );
}
