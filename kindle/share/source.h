/* The stock export is not a local attachment. Look up only the open original. */
#define DOCUMENTS "/mnt/us/documents/"
#define CATALOG "/var/local/cc.db"
extern int g_spawn_command_line_sync(const char *,char **,char **,int *,void *);
extern void g_free(void *);
extern int g_file_test(const char *,int);
extern int g_ascii_strcasecmp(const char *,const char *);
extern int g_utf8_validate(const char *,long,const char **);
extern char *g_strchomp(char *);
extern char *realpath(const char *,char *);
extern void free(void *);
extern char *strrchr(const char *,int);
extern int strncmp(const char *,const char *,__SIZE_TYPE__);
extern __SIZE_TYPE__ strlen(const char *);
extern int sqlite3_open_v2(const char *,void **,int,const char *);
extern int sqlite3_close(void *);
extern int sqlite3_prepare_v2(void *,const char *,int,void **,const char **);
extern int sqlite3_bind_text(void *,int,const char *,int,void (*)(void *));
extern int sqlite3_step(void *);
extern const char *sqlite3_column_text(void *,int);
extern int sqlite3_finalize(void *);

enum Source { UNKNOWN, NOTEBOOK, ORIGINAL, KFX, AZW, UNSUPPORTED };
typedef struct {
    unsigned epoch;
    enum Source kind;
    char relative[4096], name[4096], identity[4096];
    unsigned pages;
} Hint;

static int hex_digit(char value) {
    if (value>='0' && value<='9') return value-'0';
    if (value>='a' && value<='f') return value-'a'+10;
    if (value>='A' && value<='F') return value-'A'+10;
    return -1;
}

/* Decode exactly one named query parameter. Encoded delimiters are data. */
static int parameter(const char *query,const char *key,char *out,__SIZE_TYPE__ cap) {
    __SIZE_TYPE__ len=strlen(key);
    int found=0;
    for (const char *item=query;*item;) {
        const char *end=item;
        while (*end && *end!='&') ++end;
        if ((__SIZE_TYPE__)(end-item)>len && !strncmp(item,key,len) && item[len]=='=') {
            if (found++) return 0;
            __SIZE_TYPE__ n=0;
            for (const char *s=item+len+1;s<end;++s) {
                int c=(unsigned char)*s;
                if (c=='%') {
                    if (end-s<3) return 0;
                    int hi=hex_digit(s[1]),lo=hex_digit(s[2]);
                    if (hi<0 || lo<0) return 0;
                    c=hi*16+lo; s+=2;
                } else if (c=='+') c=' ';
                if (c<32 || c==127 || n+1>=cap) return 0;
                out[n++]=(char)c;
            }
            if (!n) return 0;
            out[n]=0;
            if (!g_utf8_validate(out,-1,0)) return 0;
        }
        item=*end ? end+1 : end;
    }
    return found==1;
}

static int notebook_source(Hint *hint,const char *context) {
    if (!context) return 0;
    const char *prefix="app://com.lab126.notebookappmanager?";
    const char *query=strstr(context,prefix);
    if (!query) return 0;
    if (query!=context) {
        if (*context!=':' || query-context<3 || query[-1]!=':') return 0;
        for (const char *s=context+1;s<query-1;++s)
            if (*s<'0' || *s>'9') return 0;
    }
    query+=strlen(prefix);
    char id[37],name[4096],pages[16],action[16];
    if (!parameter(query,"ActionType",action,sizeof action) || strcmp(action,"Open") ||
        !parameter(query,"NotebookId",id,sizeof id) || strlen(id)!=36 ||
        !parameter(query,"NotebookName",name,sizeof name) ||
        !parameter(query,"TotalPages",pages,sizeof pages)) return 0;
    for (int i=0;i<36;++i) {
        if (i==8 || i==13 || i==18 || i==23) { if (id[i]!='-') return 0; }
        else {
            int v=hex_digit(id[i]);
            if (v<0) return 0;
            id[i]="0123456789abcdef"[v];
        }
    }
    unsigned count=0;
    for (const char *s=pages;*s;++s) {
        if (*s<'0' || *s>'9' || count>1000000) return 0;
        count=count*10+(unsigned)(*s-'0');
    }
    if (!count || count>1000000) return 0;
    for (unsigned i=0;i<sizeof id;++i) hint->relative[i]=id[i];
    const __SIZE_TYPE__ name_len=strlen(name);
    for (__SIZE_TYPE__ i=0;i<=name_len;++i) hint->name[i]=name[i];
    hint->pages=count;
    hint->kind=NOTEBOOK;
    return 1;
}

static int confirmed_source(const Hint *hint) {
    return hint && (hint->kind==NOTEBOOK || hint->kind==ORIGINAL ||
                    hint->kind==KFX || hint->kind==AZW) && *hint->relative && *hint->name;
}

static int same_source(const Hint *first,const Hint *second) {
    return confirmed_source(first) && confirmed_source(second) &&
           first->epoch==second->epoch && first->kind==second->kind &&
           first->pages==second->pages && !strcmp(first->name,second->name) &&
           !strcmp(first->relative,second->relative) && !strcmp(first->identity,second->identity);
}

static enum Source classify(const char *path) {
    if (!path || strncmp(path,DOCUMENTS,sizeof(DOCUMENTS)-1) ||
        !g_utf8_validate(path,-1,0) || strstr(path,"/.") || strstr(path,"//"))
        return UNKNOWN;
    const char *name=path+sizeof(DOCUMENTS)-1;
    int depth=0;
    for (const char *s=name;*s;++s) {
        if ((unsigned char)*s<32 || *s==127 || *s=='\\') return UNKNOWN;
        if (*s=='/') { if (++depth>=16) return UNKNOWN; name=s+1; }
    }
    const char *ext=strrchr(name,'.');
    if (!ext || strlen(name)>180 || *name==' ') return UNSUPPORTED;
    if (!g_ascii_strcasecmp(ext,".kfx")) return KFX;
    if (!g_ascii_strcasecmp(ext,".azw")) return AZW;
    if (!g_ascii_strcasecmp(ext,".pdf") || !g_ascii_strcasecmp(ext,".txt") ||
        !g_ascii_strcasecmp(ext,".mobi") || !g_ascii_strcasecmp(ext,".azw3") ||
        !g_ascii_strcasecmp(ext,".prc") || !g_ascii_strcasecmp(ext,".azw1") ||
        !g_ascii_strcasecmp(ext,".azw8") || !g_ascii_strcasecmp(ext,".azw4") ||
        !g_ascii_strcasecmp(ext,".tpz") || !g_ascii_strcasecmp(ext,".pobi") ||
        !g_ascii_strcasecmp(ext,".kdf") || !g_ascii_strcasecmp(ext,".yj"))
        return ORIGINAL;
    return UNSUPPORTED;
}

static void resolve_book(Hint *hint,const char *meta) {
    if (strlen(meta)>=sizeof hint->identity) return;
    void *db=0,*st=0;
    const char *sql="SELECT DISTINCT p_location FROM Entries "
        "WHERE p_cdeKey=json_extract(?1,'$.cdeKey') "
        "AND p_cdeType=json_extract(?1,'$.cdeType') "
        "AND p_location LIKE '" DOCUMENTS "%' LIMIT 2";
    if (!sqlite3_open_v2(CATALOG,&db,1,0) &&
        !sqlite3_prepare_v2(db,sql,-1,&st,0) &&
        !sqlite3_bind_text(st,1,meta,-1,0) && sqlite3_step(st)==100) {
        const char *path=sqlite3_column_text(st,0);
        enum Source type=classify(path);
        char *real=type==UNKNOWN ? 0 : realpath(path,0);
        if (real && !strcmp(real,path) && g_file_test(real,1) &&
            strlen(real)<sizeof hint->relative && sqlite3_step(st)==101) {
            hint->kind=type;
            const char *src=real+sizeof(DOCUMENTS)-1;
            char *dest=hint->relative;
            while ((*dest++=*src++)) {}
            const char *name=strrchr(hint->relative,'/');
            src=name ? name+1 : hint->relative;
            dest=hint->name;
            while ((*dest++=*src++)) {}
            dest=hint->identity; src=meta;
            while ((*dest++=*src++)) {}
        }
        free(real);
    }
    sqlite3_finalize(st);
    sqlite3_close(db);
}

static char *property(const char *cmd) {
    char *out=0,*err=0;
    int status=-1;
    int ok=g_spawn_command_line_sync(cmd,&out,&err,&status,0);
    g_free(err);
    if (ok && !status && out) return g_strchomp(out);
    g_free(out);
    return 0;
}

static void read_source(Hint *hint) {
    char *context=property("/usr/bin/timeout 2 /usr/bin/lipc-get-prop com.lab126.appmgrd activeContext");
    int notebook=notebook_source(hint,context);
    g_free(context);
    if (notebook) return;
    char *app=property("/usr/bin/timeout 2 /usr/bin/lipc-get-prop com.lab126.appmgrd activeApp");
    if (app && !strcmp(app,"com.lab126.booklet.reader")) {
        char *meta=property("/usr/bin/timeout 2 /usr/bin/lipc-get-prop com.lab126.yjr.annotations getCurrentBookMetadata");
        if (meta && *meta) resolve_book(hint,meta);
        g_free(meta);
    }
    g_free(app);
}
