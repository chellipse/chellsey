// std: gnu17
#include <stdio.h>
#include <stdlib.h>

int main(void) {
    char *word = NULL, *digits = NULL;
    int n = sscanf("abc 123", "%ms %3m[0-9]", &word, &digits);
    if (n == 2) printf("%s %s %b %#B\n", word, digits, 5u, 6u);
    free(word);
    free(digits);
    return n != 2;
}
