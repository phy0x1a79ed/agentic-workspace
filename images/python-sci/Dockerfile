FROM python:3.13.9-slim-bookworm
LABEL version="1.0" \
      description="Python 3.13 with numpy, scipy, pandas, scikit-learn, matplotlib, pillow and trimesh"
RUN pip install --no-cache-dir numpy==2.5.5 scipy==1.18.1 pandas==3.1.2 scikit-learn==1.10.0 \
      matplotlib==3.11.2 pillow==13.0.0 trimesh==5.2.6
ENV MPLBACKEND=Agg
