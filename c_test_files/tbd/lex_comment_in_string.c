/* Comment stripping runs before tokenization, so "/*" inside a macro body
   starts a block comment and swallows code up to the next closing comment.
   gcc returns 2; chellsey returns 1. */
int main(void) {
    int x = 1;
#define S "/*"
    x = 2;
/* */
    return x;
}
