/* Included ahead of every C file ps4/orbis-cc.sh compiles: functions FreeBSD's headers declare
 * and rust_orbis_shim.c defines, but the PS4 SDK's headers leave out. */
#ifndef __ASSEMBLER__
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
void arc4random_buf(void *buf, size_t nbytes);
#ifdef __cplusplus
}
#endif
#endif
