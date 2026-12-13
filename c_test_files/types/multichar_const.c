/* Multi-character character constants (6.4.5.5p13): the value is
   implementation-defined; gcc packs the bytes big-endian into the `int`,
   wrapping past four bytes, and so does chellsey. Type is `int`. */
int main(void) {
    if ('ab' != 0x6162 || 'ab' != 'a' * 256 + 'b') {
        return 1;
    }
    if ('abc' != 0x616263) {
        return 2;
    }
    if ('abcd' != 0x61626364) {
        return 3;
    }
    if ('abcde' != 0x62636465) { /* past four bytes: the low four survive */
        return 4;
    }
    if ('\na' != 0x0a61 || '\0a' != 97) { /* escapes are elements too */
        return 5;
    }
    if ('a\377' != 0x61ff || '\377b' != 0xff62) { /* bytes pack unsigned here */
        return 6;
    }
    if ('\xff' != -1) { /* but a single character still goes through `char` */
        return 7;
    }
    if (sizeof('ab') != 4) {
        return 8;
    }
    _Static_assert('ab' == 0x6162);
    switch ('ab') { /* an integer constant expression (6.6) */
    case 0x6162:
        return 0;
    default:
        return 9;
    }
}
