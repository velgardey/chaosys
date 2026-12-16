# BuildKit mounts the local trust bundle only while Cargo fetches locked crates.
if [ -r /etc/ssl/certs/ca-certificates.crt ]; then
    docker build --secret id=cargo_ca,src=/etc/ssl/certs/ca-certificates.crt -t chaosys-cli:local .
else
    docker build -t chaosys-cli:local .
fi
