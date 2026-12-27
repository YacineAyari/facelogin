/* Lance l'assistant facelogin. S'il reconnait le visage : PAM_SUCCESS, et son eventuelle sortie
 * (mot de passe descelle, a la connexion seulement) devient PAM_AUTHTOK pour ouvrir le trousseau. */
#define _GNU_SOURCE
#define PAM_SM_AUTH
#include <errno.h>
#include <fcntl.h>
#include <security/pam_ext.h>
#include <security/pam_modules.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <signal.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <unistd.h>
#define HELPER "/opt/facelogin/service/facelogin-pam"

static const char *item(pam_handle_t *h, int type) {
    const void *v = NULL;
    return pam_get_item(h, type, &v) == PAM_SUCCESS && v ? v : "";
}

PAM_EXTERN int pam_sm_authenticate(pam_handle_t *h, int flags, int argc, const char **argv) {
    const char *user = NULL, *mode = argc > 0 ? argv[0] : "visage";
    char buf[1025], *env[6] = {0};
    size_t n = 0;
    ssize_t r;
    int fd[2], st = 0, i, ret = PAM_AUTH_ERR;
    (void)flags;
    if (pam_get_user(h, &user, NULL) != PAM_SUCCESS || !user || !*user)
        return PAM_AUTH_ERR;
    env[0] = strdup("PAM_TYPE=auth");
    env[1] = strdup("PATH=/usr/bin:/bin");
    if (asprintf(&env[2], "PAM_USER=%s", user) < 0) env[2] = NULL;
    if (env[2] && asprintf(&env[3], "PAM_SERVICE=%s", item(h, PAM_SERVICE)) < 0) env[3] = NULL;
    if (env[3] && asprintf(&env[4], "PAM_RHOST=%s", item(h, PAM_RHOST)) < 0) env[4] = NULL;
    if (!env[0] || !env[1] || !env[2] || !env[3] || !env[4] || pipe2(fd, O_CLOEXEC) != 0)
        goto out;
    pid_t parent = getpid(), pid = fork();
    if (pid == 0) {
        if (prctl(PR_SET_PDEATHSIG, SIGKILL) != 0 || getppid() != parent) _exit(126); /* GDM a abandonne */
        char *args[] = {(char *)HELPER, (char *)mode, NULL};
        int null = open("/dev/null", O_RDWR);
        if (null < 0 || dup2(null, 0) < 0 || dup2(fd[1], 1) < 0 || dup2(null, 2) < 0) _exit(126);
        if (close_range(3, ~0U, 0) != 0) _exit(126);
        execve(HELPER, args, env);
        _exit(127);
    }
    close(fd[1]);
    if (pid > 0) {
        while (n < sizeof buf && ((r = read(fd[0], buf + n, sizeof buf - n)) > 0 || (r < 0 && errno == EINTR)))
            if (r > 0) n += (size_t)r;
        close(fd[0]);
        while ((r = waitpid(pid, &st, 0)) < 0 && errno == EINTR) {}
        if (r == pid && WIFEXITED(st) && WEXITSTATUS(st) == 0 && n < sizeof buf) {
            buf[n] = 0;
            ret = PAM_SUCCESS;
            if (n && (strlen(buf) != n || pam_set_item(h, PAM_AUTHTOK, buf) != PAM_SUCCESS)) ret = PAM_AUTH_ERR;
        }
        explicit_bzero(buf, sizeof buf);
    } else
        close(fd[0]);
out:
    for (i = 0; i < 5; i++) free(env[i]);
    return ret;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *h, int flags, int argc, const char **argv) {
    (void)h; (void)flags; (void)argc; (void)argv;
    return PAM_IGNORE;
}
