/* Embed parameters after a direct header-name token are not macro-expanded
   because resource_operand skips expand when the first token is PPKind::Header
   (N3220 6.10.4.1p6). gcc returns 42; chellsey rejects `IE`. */
#define IE if_empty(42)
int main(void) {
    int x =
#embed "/dev/null" IE
    ;
    return x;
}
