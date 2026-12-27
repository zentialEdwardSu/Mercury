/* Private job handoff. All filesystem operations after opening the directory
 * use its descriptor, never the mutable pathname. */
extern int open(const char *,int,...);
extern int openat(int,const char *,int,...);
extern int close(int);
extern int getpid(void);
extern unsigned geteuid(void);
extern int snprintf(char *,__SIZE_TYPE__,const char *,...);
extern long write(int,const void *,__SIZE_TYPE__);
extern int fsync(int);
extern int fchmod(int,unsigned);
extern int unlinkat(int,const char *,int);
extern int renameat(int,const char *,int,const char *);

#define MERCURY_O_DIRECTORY 040000
#define MERCURY_O_NOFOLLOW 0100000
#define MERCURY_O_CLOEXEC 02000000
#define MERCURY_O_WRONLY 1
#define MERCURY_O_CREAT 0100
#define MERCURY_O_EXCL 0200

static int secure_directory(int fd,int private) {
    char cmd[128], expected[32];
    int n=snprintf(cmd,sizeof cmd,"/usr/bin/stat -L -c %%u:%%a /proc/%d/fd/%d",getpid(),fd);
    if (n<0 || (__SIZE_TYPE__)n>=sizeof cmd) return 0;
    char *info=property(cmd);
    if (!info) {
        n=snprintf(cmd,sizeof cmd,"/bin/stat -L -c %%u:%%a /proc/%d/fd/%d",getpid(),fd);
        if (n<0 || (__SIZE_TYPE__)n>=sizeof cmd) return 0;
        info=property(cmd);
    }
    if (!info) return 0;
    n=snprintf(expected,sizeof expected,"%u:",geteuid());
    int valid=0;
    if (n>0 && (__SIZE_TYPE__)n<sizeof expected && !strncmp(info,expected,(__SIZE_TYPE__)n)) {
        const char *mode=info+n;
        if (private) valid=!strcmp(mode,"700");
        else if (strlen(mode)==3) valid=mode[0]>='0' && mode[0]<='7' &&
            mode[1]>='0' && mode[1]<='7' && mode[2]>='0' && mode[2]<='7' &&
            !((mode[1]-'0')&2) && !((mode[2]-'0')&2);
    }
    g_free(info);
    return valid;
}

static int write_all(int fd,const char *s,__SIZE_TYPE__ size) {
    while (size) {
        long n=write(fd,s,size);
        if (n<=0) return 0;
        s+=n; size-=(__SIZE_TYPE__)n;
    }
    return 1;
}

static int write_literal(int fd,const char *s) { return write_all(fd,s,strlen(s)); }

static int write_json_string(int fd,const char *s) {
    if (!write_literal(fd,"\"")) return 0;
    for (;*s;++s) {
        unsigned char c=(unsigned char)*s;
        if (c=='"' || c=='\\') {
            char escape[2]={'\\',(char)c};
            if (!write_all(fd,escape,2)) return 0;
        } else if (c<32) {
            char escape[6]={'\\','u','0','0',"0123456789abcdef"[c>>4],"0123456789abcdef"[c&15]};
            if (!write_all(fd,escape,6)) return 0;
        } else if (!write_all(fd,s,1)) return 0;
    }
    return write_literal(fd,"\"");
}

static int write_share(int fd,const Hint *hint) {
    char pages[40];
    int n=snprintf(pages,sizeof pages,",\"pages\":%u}\n",hint->pages);
    return n>0 && (__SIZE_TYPE__)n<sizeof pages &&
        write_literal(fd,hint->kind==NOTEBOOK ? "{\"v\":1,\"type\":\"notebook\",\"source\":" :
                                                "{\"v\":1,\"type\":\"book\",\"source\":") &&
        write_json_string(fd,hint->relative) && write_literal(fd,",\"name\":") &&
        write_json_string(fd,hint->name) && write_literal(fd,pages);
}

static int publish_share(const Hint *hint) {
    if (!confirmed_source(hint)) return 0;
    int parent=open("/pdata",MERCURY_O_DIRECTORY|MERCURY_O_NOFOLLOW|MERCURY_O_CLOEXEC);
    if (parent<0) return 0;
    int dir=secure_directory(parent,0) ?
        openat(parent,APP_PACKAGE,MERCURY_O_DIRECTORY|MERCURY_O_NOFOLLOW|MERCURY_O_CLOEXEC) : -1;
    close(parent);
    if (dir<0) return 0;
    int ok=0;
    if (secure_directory(dir,1)) {
        char temp[64];
        int n=snprintf(temp,sizeof temp,".share-%d-%u.tmp",getpid(),hint->epoch);
        if (n>0 && (__SIZE_TYPE__)n<sizeof temp) {
            int fd=openat(dir,temp,MERCURY_O_WRONLY|MERCURY_O_CREAT|MERCURY_O_EXCL|MERCURY_O_NOFOLLOW|MERCURY_O_CLOEXEC,0600);
            if (fd>=0) {
                ok=!fchmod(fd,0600) && write_share(fd,hint) && !fsync(fd);
                if (close(fd)) ok=0;
                if (ok) ok=!renameat(dir,temp,dir,"share.json");
                if (!ok) unlinkat(dir,temp,0);
                if (ok) (void)fsync(dir);
            }
        }
    }
    close(dir);
    return ok;
}
