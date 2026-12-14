// std: c17
/* Universal character names in identifiers designate the same identifier as
   the literal Unicode character (N3220 6.4.2.1, 6.4.3.1). */
#define \u00e9_mac 10
#define α_mac 5
#define WRAP(\u00e9) (é + 1)
#define CAT(a, b) a ## b

int main(void) {
    int \u00e9 = 20;
    int a\u00e91 = 7;
    int \u03b1 = 3;
    int \u4e2d = 2;
    /* `$` spelled by UCN names the same identifier character as plain
       `$` (gcc accepts; 6.4.3p2 allows $ below 0x00A0) */
    int \u0024x = 1;
    int a\u0024b = 2;
    /* combining marks continue an identifier (XID_Continue) */
    int a\u0301 = 1;
    int b\u20d0 = 2;
    return é + \U000000e9 - 20 + aé1 + CAT(a, \u00e91) - 7 + α + 中
         + é_mac + \u03b1_mac + WRAP(4) + \u0024x + a\u0024b - 3
         + a\u0301 + b\u20d0 - 3;
}
