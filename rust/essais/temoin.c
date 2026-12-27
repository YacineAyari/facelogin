/* Module PAM d'essai : ecrit dans ./jeton le mot de passe transmis par le module precedent, sans rien demander. */
#include <security/pam_modules.h>
#include <stdio.h>
#include <string.h>
int pam_sm_authenticate(pam_handle_t *h, int f, int c, const char **v) {
    const void *p = NULL; (void)f; (void)c; (void)v;
    FILE *o = fopen("jeton", "w");
    if (!o) return PAM_SYSTEM_ERR;
    if (pam_get_item(h, PAM_AUTHTOK, &p) == PAM_SUCCESS && p) { fputc('=', o); fwrite(p, 1, strlen(p), o); }
    return fclose(o) ? PAM_SYSTEM_ERR : PAM_SUCCESS;
}
int pam_sm_setcred(pam_handle_t *h, int f, int c, const char **v) { (void)h; (void)f; (void)c; (void)v; return PAM_IGNORE; }
