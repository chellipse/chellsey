// std: c17
/* Non-ASCII plain character constants pack their UTF-8 bytes big-endian (matching gcc). */
#include <stdio.h>

#if 'é' != 0xc3a9
#error "preprocessor mismatch for 'é'"
#endif
#if '\u00e9' != 0xc3a9
#error "preprocessor mismatch for '\\u00e9'"
#endif

int main(void) {
    printf("%d %x\n", 'é', (unsigned)'é');
    printf("%d %x\n", '€', (unsigned)'€');
    printf("%d %x\n", '😀', (unsigned)'😀');
    printf("%d %x\n", 'aé', (unsigned)'aé');
    printf("%d %x\n", 'éa', (unsigned)'éa');
    printf("%d %x\n", 'éé', (unsigned)'éé');
    printf("%d %x\n", '\u00e9', (unsigned)'\u00e9');
    printf("%d %x\n", 'a😀', (unsigned)'a😀');
    return 0;
}
