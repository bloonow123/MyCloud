<!-- cloud:note linux-tools -->

# Linux 工具

<!-- cloud:topics 计算机 / Linux 工具|工作 / 服务器 -->

从要解决的问题出发找命令。

<!-- cloud:point socket-listener -->
## ss 与监听端口

确认代理端口是否在监听时，可以用 `ss -lnt 'sport = :7890'`。其中 l 选出监听套接字，n 显示数字端口，t 只看 TCP。

<!-- cloud:point copy-tree -->
## rsync 同步目录

源目录末尾的 `/` 是反斜杠。写上它时，rsync 复制的是源目录的内容。

<!-- cloud:section copy-check -->
## 同步前核对

再次检查源路径末尾的反斜杠 `/`，确认同步范围。可以先使用 dry-run 查看预计变化。

<!-- cloud:point process-files -->
## 进程打开的文件

lsof 可以从进程和打开文件的关系查找线索。

<!-- cloud:point shell-pipe -->
## 管道

前一个程序的标准输出成为后一个程序的标准输入。
