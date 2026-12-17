ARG BASE=scratch
FROM ${BASE}
USER 65534:65534
ENV HOME=/tmp XDG_DATA_HOME=/tmp/data XDG_CONFIG_HOME=/tmp/config
COPY --chmod=0444 start.sh /start.sh
ENTRYPOINT ["/bin/sh", "/start.sh"]
