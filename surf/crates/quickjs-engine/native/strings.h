/* Load platform declarations first: C23 hosts may define generic string macros. */
#include <stddef.h>
#include <string.h>

void *surf_quickjs_native_memchr(const void *, int, size_t);
char *surf_quickjs_native_strchr(const char *, int);
char *surf_quickjs_native_strrchr(const char *, int);
int surf_quickjs_native_strcmp(const char *, const char *);

#undef memchr
#undef strchr
#undef strrchr
#undef strcmp
#define memchr surf_quickjs_native_memchr
#define strchr surf_quickjs_native_strchr
#define strrchr surf_quickjs_native_strrchr
#define strcmp surf_quickjs_native_strcmp
