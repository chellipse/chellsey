/* included by pragma_pack.c: a header's `#pragma pack` state carries on
   past its end */
#pragma pack(push, 2)
struct from_header { char c; long l; };
#pragma pack(4)
