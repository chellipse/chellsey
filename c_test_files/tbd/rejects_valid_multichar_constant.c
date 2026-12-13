/* Valid (implementation-defined value) C23: multi-character character
   constant. gcc accepts -std=c23 -pedantic-errors (only -Wmultichar
   warning; value is implementation-defined, not a constraint violation).
   chellsey rejects with "character constant must hold exactly one
   character (TBD)". Note: unsure whether upstream wants this accepted
   or precisely diagnosed; recorded as observed. */
int main(void) { return 'ab' == 0; }
