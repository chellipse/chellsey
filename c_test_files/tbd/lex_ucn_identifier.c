/* Universal character names in identifiers (N3220 6.4.2.1, 6.4.3) are lexed as
   PPKind::UCN and rejected by PPToken::promote. gcc returns 42; chellsey
   rejects `\u00e9` with `unhandled preprocessing token`. */
int main(void) {
    int \u00e9 = 42;
    return \u00e9;
}
